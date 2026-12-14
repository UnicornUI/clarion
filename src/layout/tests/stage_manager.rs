use super::*;

fn workspace_cards(layout: &Layout<TestWindow>) -> Vec<StageWorkspaceCard> {
    let output = layout.outputs().next().unwrap().clone();
    layout.stage_manager_workspaces(&output)
}

fn window_ids(layout: &Layout<TestWindow>) -> Vec<u64> {
    layout
        .windows()
        .map(|(_, window)| window.core_id())
        .collect()
}

#[test]
fn workspace_rail_lists_each_workspace_with_its_own_windows() {
    let mut layout = check_ops([
        Op::AddOutput(1),
        Op::AddNamedWorkspace {
            ws_name: 1,
            output_name: Some(1),
            layout_config: None,
        },
        Op::AddWindow {
            params: TestWindowParams::new(0),
        },
        Op::AddWindow {
            params: TestWindowParams::new(1),
        },
        Op::CompleteAnimations,
    ]);
    let output = layout.outputs().next().unwrap().clone();
    let window = *layout
        .active_monitor_ref()
        .unwrap()
        .active_workspace_ref()
        .active_window()
        .unwrap()
        .id();
    let target = layout
        .stage_manager_workspaces(&output)
        .iter()
        .find(|card| !card.active)
        .unwrap()
        .id;
    let target_index = layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(target)
        .unwrap();
    layout.move_to_workspace(Some(&window), target_index, ActivateWindow::No);

    let cards = workspace_cards(&layout);
    assert!(cards.len() >= 2, "every workspace is a rail card");
    let active = cards.iter().find(|card| card.active).unwrap();
    assert_eq!(active.members.len(), 1);
    let live = window_ids(&layout);
    assert!(cards
        .iter()
        .flat_map(|card| card.members.iter())
        .all(|id| live.contains(id)));
    assert_eq!(
        cards.iter().flat_map(|card| card.members.iter()).count(),
        live.len(),
        "the rail partitions the live windows by workspace"
    );
    let focused = layout
        .active_monitor_ref()
        .unwrap()
        .active_workspace_ref()
        .active_window()
        .unwrap()
        .core_id();
    assert_eq!(
        active.focused,
        Some(focused),
        "the card names the focused member that the rail will texture and fly"
    );
    for card in &cards {
        if let Some(focused) = card.focused {
            assert!(
                card.members.contains(&focused),
                "the focused member is one of the workspace's live windows"
            );
        }
    }
}

#[test]
fn workspace_member_order_stays_in_layout_order_when_focus_changes() {
    let layout = check_ops([
        Op::AddOutput(1),
        Op::AddWindow {
            params: TestWindowParams::new(0),
        },
        Op::AddWindow {
            params: TestWindowParams::new(1),
        },
        Op::AddWindow {
            params: TestWindowParams::new(2),
        },
        Op::CompleteAnimations,
    ]);
    let before = workspace_cards(&layout)
        .into_iter()
        .find(|card| card.active)
        .unwrap()
        .members;

    let layout = check_ops([
        Op::AddOutput(1),
        Op::AddWindow {
            params: TestWindowParams::new(0),
        },
        Op::AddWindow {
            params: TestWindowParams::new(1),
        },
        Op::AddWindow {
            params: TestWindowParams::new(2),
        },
        Op::FocusWindow(1),
        Op::CompleteAnimations,
    ]);
    let after = workspace_cards(&layout)
        .into_iter()
        .find(|card| card.active)
        .unwrap()
        .members;

    assert_eq!(before, after, "focus must not reorder rail members");
}

#[test]
fn switching_workspaces_preserves_each_workspaces_layout() {
    let mut layout = check_ops([
        Op::AddOutput(1),
        Op::AddNamedWorkspace {
            ws_name: 1,
            output_name: Some(1),
            layout_config: None,
        },
        Op::AddWindow {
            params: TestWindowParams::new(0),
        },
        Op::AddWindow {
            params: TestWindowParams::new(1),
        },
        Op::MoveWindowToWorkspace {
            window_id: Some(0),
            workspace_idx: 1,
        },
        Op::CompleteAnimations,
    ]);
    let output = layout.outputs().next().unwrap().clone();
    let cards = layout.stage_manager_workspaces(&output);
    let first_active = cards.iter().find(|card| card.active).unwrap().id;
    let other = cards.iter().find(|card| !card.active).unwrap().id;
    let other_mode = layout
        .monitor_for_output(&output)
        .unwrap()
        .active_workspace_ref()
        .tiling_mode();

    assert!(layout.switch_workspace_on_output(&output, other));
    assert_eq!(
        layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        other
    );
    assert!(layout.switch_workspace_on_output(&output, first_active));
    assert_eq!(
        layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .id(),
        first_active
    );
    assert_eq!(
        layout
            .monitor_for_output(&output)
            .unwrap()
            .active_workspace_ref()
            .tiling_mode(),
        other_mode,
        "switching workspaces must not rewrite the tiling mode"
    );
}

#[test]
fn stage_manager_does_not_collect_or_hide_windows() {
    let mut options = Options::default();
    options.overview.stage_manager.on = true;
    let layout = check_ops_with_options(
        options,
        [
            Op::AddOutput(1),
            Op::AddWindow {
                params: TestWindowParams::new(0),
            },
            Op::AddWindow {
                params: TestWindowParams::new(1),
            },
            Op::AddWindow {
                params: TestWindowParams::new(2),
            },
            Op::CompleteAnimations,
        ],
    );
    let output = layout.outputs().next().unwrap().clone();
    let policy = layout.window_policy(&output);
    assert_eq!(policy.arrangement, Arrangement::Tiling);
    assert!(!policy.collects_hidden_windows());
    assert!(layout
        .active_monitor_ref()
        .unwrap()
        .stage_hidden()
        .is_empty());
    assert_eq!(
        layout
            .active_monitor_ref()
            .unwrap()
            .active_workspace_ref()
            .windows()
            .count(),
        3,
        "all three windows stay in the active workspace"
    );
    let cards = workspace_cards(&layout);
    let active = cards.iter().find(|card| card.active).unwrap();
    assert_eq!(active.members.len(), 3);
}

#[test]
fn dragging_a_window_onto_a_workspace_card_moves_only_that_window() {
    let mut layout = check_ops([
        Op::AddOutput(1),
        Op::AddNamedWorkspace {
            ws_name: 1,
            output_name: Some(1),
            layout_config: None,
        },
        Op::AddWindow {
            params: TestWindowParams::new(0),
        },
        Op::CompleteAnimations,
    ]);
    let output = layout.outputs().next().unwrap().clone();
    let window = layout
        .active_monitor_ref()
        .unwrap()
        .active_workspace_ref()
        .active_window()
        .unwrap()
        .id()
        .clone();
    let target = layout
        .stage_manager_workspaces(&output)
        .iter()
        .find(|card| !card.active)
        .unwrap()
        .id;
    assert!(layout.interactive_move_begin(window.clone(), &output, Point::from((100., 100.))));
    for step in 1..=5 {
        assert!(layout.interactive_move_update(
            &window,
            Point::from((100., 100.)),
            output.clone(),
            Point::from((100. + 100. * step as f64, 100. + 100. * step as f64)),
        ));
    }
    assert!(layout.move_interactive_window_to_workspace(&window, target));
    let target_card = layout
        .stage_manager_workspaces(&output)
        .into_iter()
        .find(|card| card.id == target)
        .unwrap();
    let core_id = layout
        .windows()
        .find_map(|(_, candidate)| (candidate.id() == &window).then(|| candidate.core_id()))
        .unwrap();
    assert!(target_card.members.contains(&core_id));
    let moved = layout
        .workspaces()
        .flat_map(|(_, _, workspace)| workspace.tiles())
        .find(|tile| tile.window().id() == &window)
        .unwrap();
    assert_eq!(
        moved.render_offset(),
        Point::from((0., 0.)),
        "rail drop must not keep the drag/workspace transition offset"
    );
    assert!(
        !moved.is_moving_between_workspaces(),
        "rail drop must not draw a full-screen between-workspace flight"
    );
}

#[test]
fn moving_a_window_to_another_workspace_keeps_both_workspace_models_valid() {
    let mut layout = check_ops([
        Op::AddOutput(1),
        Op::AddNamedWorkspace {
            ws_name: 1,
            output_name: Some(1),
            layout_config: None,
        },
        Op::AddWindow {
            params: TestWindowParams::new(0),
        },
        Op::AddWindow {
            params: TestWindowParams::new(1),
        },
        Op::CompleteAnimations,
    ]);
    let output = layout.outputs().next().unwrap().clone();
    let moved_window = *layout
        .active_monitor_ref()
        .unwrap()
        .active_workspace_ref()
        .active_window()
        .unwrap()
        .id();
    let target = layout
        .stage_manager_workspaces(&output)
        .iter()
        .find(|card| !card.active)
        .unwrap()
        .id;
    let target_index = layout
        .monitor_for_output(&output)
        .unwrap()
        .idx_of_ws(target)
        .unwrap();
    layout.move_to_workspace(Some(&moved_window), target_index, ActivateWindow::No);
    let cards = layout.stage_manager_workspaces(&output);
    let target_card = cards.iter().find(|card| card.id == target).unwrap();
    let moved_core = layout
        .windows()
        .find_map(|(_, window)| (window.id() == &moved_window).then(|| window.core_id()))
        .unwrap();
    assert!(target_card.members.contains(&moved_core));
}
