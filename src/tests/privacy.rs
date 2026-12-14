use clarion_config::{BlockOutFrom, BlockOutKind, BlockOutTarget, Config, WindowRule};
use smithay::utils::{Point, Scale};

use super::Fixture;
use crate::layout::LayoutElement as _;
use crate::render_helpers::xray::XrayPos;
use crate::render_helpers::{RenderCtx, RenderTarget};

#[test]
fn should_hide_requires_both_a_blocked_out_target_and_the_hide_kind() {
    let hide_capture = Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture));
    let hide_cast = Some(BlockOutFrom::hide(BlockOutTarget::Screencast));
    let fill_capture = Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture));

    // The output always shows the window.
    assert!(!RenderTarget::Output.should_hide(hide_capture));
    assert!(!RenderTarget::Output.should_hide(fill_capture));

    // ScreenCapture blocks out everything except the output.
    assert!(RenderTarget::ScreenCapture.should_hide(hide_capture));
    assert!(RenderTarget::Screencast.should_hide(hide_capture));

    // A cast-only rule leaves screen capture untouched.
    assert!(!RenderTarget::ScreenCapture.should_hide(hide_cast));
    assert!(RenderTarget::Screencast.should_hide(hide_cast));

    // Filling still blocks out, but never hides.
    assert!(!RenderTarget::ScreenCapture.should_hide(fill_capture));
    assert!(RenderTarget::ScreenCapture.should_block_out(fill_capture));
    assert_eq!(fill_capture.unwrap().kind, BlockOutKind::Fill);
}

fn create_window(f: &mut Fixture, client: super::client::ClientId) {
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
}

fn render_element_count(f: &mut Fixture, target: RenderTarget) -> usize {
    let state = f.clarion_state();
    let clarion = &state.clarion;
    let mapped = clarion.layout.active_window().unwrap().clone();
    let mut count = 0usize;

    macro_rules! count {
        ($renderer:expr) => {{
            let renderer = $renderer;
            mapped.render_normal(
                RenderCtx {
                    renderer,
                    target,
                    xray: None,
                },
                Point::from((0., 0.)),
                Scale::from(1.0),
                1.,
                &mut |_elem| count += 1,
            );
        }};
    }

    state
        .backend
        .with_renderer(|renderer| match renderer {
            crate::render_helpers::renderer::AnyRenderer::Gles(renderer) => count!(renderer),
            crate::render_helpers::renderer::AnyRenderer::Native(renderer) => count!(renderer),
        })
        .unwrap();
    count
}

#[test]
fn hidden_window_renders_nothing_for_screen_capture_but_still_renders_on_output() {
    let mut config = Config::default();
    let privacy = BlockOutFrom::hide(BlockOutTarget::ScreenCapture);
    config.window_rules.push(WindowRule {
        block_out_from: Some(privacy),
        ..Default::default()
    });

    let mut f = Fixture::with_config(config);
    f.init_gles_renderer();
    f.add_output(1, (1280, 800));
    let client = f.add_client();
    create_window(&mut f, client);

    // Sanity: the rule reached the mapped window.
    assert_eq!(
        f.clarion()
            .layout
            .active_window()
            .unwrap()
            .rules()
            .block_out_from,
        Some(privacy)
    );

    assert!(render_element_count(&mut f, RenderTarget::Output) > 0);
    assert_eq!(render_element_count(&mut f, RenderTarget::ScreenCapture), 0);
}

#[test]
fn filled_window_renders_one_solid_element_for_screen_capture() {
    let mut config = Config::default();
    config.window_rules.push(WindowRule {
        block_out_from: Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture)),
        ..Default::default()
    });

    let mut f = Fixture::with_config(config);
    f.init_gles_renderer();
    f.add_output(1, (1280, 800));
    let client = f.add_client();
    create_window(&mut f, client);

    assert!(render_element_count(&mut f, RenderTarget::Output) > 0);
    assert_eq!(render_element_count(&mut f, RenderTarget::ScreenCapture), 1);
}

fn scene_element_count(f: &mut Fixture, target: RenderTarget) -> usize {
    let state = f.clarion_state();
    let clarion = &state.clarion;
    let workspace = clarion.layout.active_workspace().unwrap();
    let tile = workspace.tiles_with_render_positions().next().unwrap().0;
    let mut count = 0usize;

    macro_rules! count {
        ($renderer:expr) => {{
            let renderer = $renderer;
            tile.scene().render(
                RenderCtx {
                    renderer,
                    target,
                    xray: None,
                },
                Point::from((0., 0.)),
                XrayPos::default(),
                false,
                &mut |_elem| count += 1,
            );
        }};
    }

    state
        .backend
        .with_renderer(|renderer| match renderer {
            crate::render_helpers::renderer::AnyRenderer::Gles(renderer) => count!(renderer),
            crate::render_helpers::renderer::AnyRenderer::Native(renderer) => count!(renderer),
        })
        .unwrap();
    count
}

#[test]
fn hidden_window_scene_renders_nothing_for_screen_capture() {
    let mut config = Config::default();
    config.window_rules.push(WindowRule {
        block_out_from: Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture)),
        ..Default::default()
    });

    let mut f = Fixture::with_config(config);
    f.init_gles_renderer();
    f.add_output(1, (1280, 800));
    let client = f.add_client();
    create_window(&mut f, client);

    // The shared tile scene is what every layout (scrolling, floating, dwindle) renders through.
    assert!(scene_element_count(&mut f, RenderTarget::Output) > 0);
    assert_eq!(scene_element_count(&mut f, RenderTarget::ScreenCapture), 0);
}
