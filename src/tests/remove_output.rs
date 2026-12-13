use super::*;
use crate::tests::client::LayerConfigureProps;

#[test]
fn set_fullscreen_on_removed_output_does_not_panic() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    f.add_output(2, (1280, 720));

    let id = f.add_client();

    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.roundtrip(id);

    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(id);

    // Grab the second output's wl_output proxy on the client side.
    let wl_output = f.client(id).output("headless-2");

    // Remove the output on the clarion side. Its wl_output global is disabled but not yet
    // destroyed, so the client's wl_output resource is still valid and usable.
    let output = f.clarion_output(2);
    f.clarion().remove_output(&output);

    // Request fullscreen on the now-removed wl_output. clarion must not panic.
    let window = f.client(id).window(&surface);
    window.set_fullscreen(Some(&wl_output));
    f.double_roundtrip(id);
}

#[test]
fn layer_surface_destroyed_after_output_removal_is_dropped() {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
        Anchor, KeyboardInteractivity,
    };

    let mut f = Fixture::new();
    f.add_output(1, (1280, 800));
    f.add_output(2, (1600, 1000));
    let client = f.add_client();
    f.double_roundtrip(client);

    let output = f.client(client).output("headless-2");
    let panel = f
        .client(client)
        .create_layer(Some(&output), Layer::Overlay, "stale-layer".into());
    let surface = panel.surface.clone();
    panel.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right),
        size: Some((0, 0)),
        exclusive_zone: Some(-1),
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    panel.commit();
    f.double_roundtrip(client);
    let panel = f.client(client).layer(&surface);
    panel.attach_new_buffer();
    panel.set_size(1280, 800);
    panel.ack_last_and_commit();
    f.double_roundtrip(client);
    assert_eq!(f.clarion().mapped_layer_surfaces.len(), 1);

    // The output goes away first; the layer surface is destroyed afterwards, when its
    // output is no longer in the layout.
    let target = f.clarion_output(2);
    f.clarion().remove_output(&target);

    f.client(client).layer(&surface).layer_surface.destroy();
    f.double_roundtrip(client);

    assert!(
        f.clarion().mapped_layer_surfaces.is_empty(),
        "a layer destroyed after its output must not stay in mapped_layer_surfaces"
    );
}
