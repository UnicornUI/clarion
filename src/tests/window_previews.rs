use clarion_config::{Config, Workspace, WorkspaceName};

use super::client::ClientId;
use super::Fixture;
use crate::layout::LayoutElement as _;
use crate::render_helpers::{RenderCtx, RenderTarget};
use crate::scene::OutputRenderElements;

fn add_window(f: &mut Fixture, client: ClientId, color: [u32; 4]) {
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    let buffer =
        window
            .spbm
            .create_u32_rgba_buffer(color[0], color[1], color[2], color[3], &window.qh, ());
    window.surface.attach(Some(&buffer), 0, 0);
    window.set_size(1100, 700);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
}

#[test]
fn live_preview_requests_keep_compositor_owned_geometry() {
    let mut f = Fixture::new();
    f.add_output(1, (1280, 800));
    let output = f.clarion_output(1).name();
    f.clarion_state().clarion.set_window_previews(
        output.clone(),
        0.75,
        vec![clarion_ipc::WindowPreview {
            id: 7,
            x: 40.,
            y: 50.,
            width: 320.,
            height: 200.,
        }],
    );
    let previews = f.clarion_state().clarion.window_previews.clone();
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0].output, output);
    assert_eq!(previews[0].id, 7);
    assert_eq!(previews[0].rect.size, (320., 200.).into());
    assert_eq!(previews[0].opacity, 0.75);

    f.clarion_state()
        .clarion
        .set_window_previews(output, 1., Vec::new());
    assert!(f.clarion_state().clarion.window_previews.is_empty());
}

#[test]
fn live_previews_are_compositor_scene_elements() {
    let mut config = Config {
        workspaces: ["first"]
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
    config.layout.auto_stack_new_windows = false;

    let mut f = Fixture::with_config(config);
    f.init_gles_renderer();
    f.add_output(1, (1280, 800));
    let output = f.clarion_output(1);
    f.clarion().output_resized(&output);
    let client = f.add_client();
    add_window(&mut f, client, [0, 0, u32::MAX, u32::MAX]);
    f.clarion().update_render_elements(None);
    f.double_roundtrip(client);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();

    let id = f
        .clarion()
        .layout
        .active_monitor_ref()
        .unwrap()
        .active_workspace_ref()
        .active_window()
        .unwrap()
        .id()
        .get();
    f.clarion_state().clarion.set_window_previews(
        output.name(),
        1.,
        vec![clarion_ipc::WindowPreview {
            id,
            x: 80.,
            y: 90.,
            width: 320.,
            height: 200.,
        }],
    );

    let state = f.clarion_state();
    let clarion = &mut state.clarion;
    clarion.update_render_elements(None);
    let elements = state
        .backend
        .with_renderer(|renderer| match renderer {
            crate::render_helpers::renderer::AnyRenderer::Gles(renderer) => clarion.render_to_vec(
                RenderCtx {
                    renderer,
                    target: RenderTarget::Output,
                    xray: None,
                },
                &output,
                false,
            ),
            crate::render_helpers::renderer::AnyRenderer::Native(_) => {
                panic!("the fixture has a GLES renderer")
            }
        })
        .expect("a renderer");
    assert!(elements
        .iter()
        .any(|element| matches!(element, OutputRenderElements::WindowMruUi(_))));
}
