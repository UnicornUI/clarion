use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::{Id, Kind};
use smithay::backend::renderer::ImportMem;
use smithay::utils::{Rectangle, Transform};

use super::Fixture;
use crate::render_helpers::mesh::{MeshRenderElement, MeshVertex};
use crate::render_helpers::renderer::AnyRenderer;
use crate::render_helpers::render_to_vec;

fn render_solid_mesh_quad(width: i32, height: i32, radius: f32) -> (Vec<u8>, usize) {
    let mut f = Fixture::new();
    f.init_gles_renderer();
    f.clarion_state().backend.headless().with_primary_renderer(|renderer| {
        let buffer = renderer
            .import_memory(&[0, 0, 255, 255], Fourcc::Argb8888, (1, 1).into(), false)
            .unwrap();
        let vertices: Vec<_> = [[0., 0.], [0., 1.], [1., 1.], [0., 0.], [1., 1.], [1., 0.]]
            .map(|position| MeshVertex { position, uv: position, local: position })
            .to_vec();
        let plane = (f64::from(width), f64::from(height)).into();
        let mesh = MeshRenderElement::new(
            Id::new(),
            Default::default(),
            buffer,
            (1., 1.).into(),
            Rectangle::from_size(plane),
            vertices,
            1.,
            Kind::Unspecified,
        )
        .with_corner_radius(radius, plane);
        let image = render_to_vec(
            renderer,
            (width, height).into(),
            1.0.into(),
            Transform::Normal,
            Fourcc::Abgr8888,
            std::iter::once(mesh),
        )
        .unwrap();
        (image, width as usize)
    })
    .unwrap()
}

#[test]
fn a_mesh_without_corner_radius_keeps_its_square_corners() {
    let (image, width) = render_solid_mesh_quad(64, 64, 0.);
    let offset = (0 * width + 0) * 4;
    assert!(image[offset + 3] > 250, "radius zero must not mask corners");
}

#[test]
fn a_mesh_corner_radius_masks_the_quad_corners() {
    let (image, width) = render_solid_mesh_quad(64, 64, 16.);
    let pixel = |x: usize, y: usize| {
        let offset = (y * width + x) * 4;
        image[offset..offset + 4].to_vec()
    };
    assert_eq!(pixel(0, 0)[3], 0, "the rounded corner is transparent");
    assert_eq!(pixel(63, 0)[3], 0);
    assert_eq!(pixel(0, 0)[0], 0, "premultiplied red must also be masked");
    assert!(pixel(32, 32)[3] > 250, "the centre is opaque");
}

#[test]
fn a_rectangular_mesh_corner_radius_masks_the_quad_corners() {
    let (image, width) = render_solid_mesh_quad(96, 48, 12.);
    let alpha = |x: usize, y: usize| image[(y * width + x) * 4 + 3];
    assert_eq!(alpha(0, 0), 0, "the top-left corner is transparent");
    assert_eq!(alpha(95, 0), 0, "the top-right corner is transparent");
    assert!(alpha(48, 24) > 250, "the centre is opaque");
}

fn native_fixture() -> Option<Fixture> {
    use crate::backend::headless::HeadlessRenderer;
    use crate::render_helpers::vulkan::native::NativeRenderer;
    use crate::render_helpers::vulkan::VulkanRenderer;

    let path = std::env::var_os("CLARION_VULKAN_TEST_NODE")?;
    let config = clarion_config::Config {
        renderer: Some(clarion_config::RendererBackendConfig::Vulkan),
        ..Default::default()
    };
    let mut f = Fixture::with_config(config);
    let node = smithay::backend::drm::DrmNode::from_path(&path).unwrap();
    let mut vk = VulkanRenderer::new();
    vk.init_from_drm_node(Some(&node)).unwrap();
    let mut renderer = NativeRenderer::new(vk).unwrap();
    crate::render_helpers::shaders::init_native(
        &mut renderer,
        &f.clarion().config.borrow().animations,
    );
    renderer
        .prepare_output_format_for_test(Fourcc::Argb8888)
        .unwrap();
    let mut headless = crate::backend::Headless::new(
        f.clarion().config.clone(),
        crate::backend::RendererBackendType::Vulkan,
    );
    headless.renderer = Some(HeadlessRenderer::Native(Box::new(renderer)));
    headless.init(&mut crate::platform::device_bridge::DeviceCoordinator::new(f.clarion()));
    f.clarion_state().backend = crate::backend::Backend::Headless(headless);
    Some(f)
}

fn render_native_solid_mesh_quad(
    f: &mut Fixture,
    width: i32,
    height: i32,
    radius: f32,
) -> (Vec<u8>, usize) {
    f.clarion_state()
        .backend
        .headless()
        .with_renderer(|renderer| {
            let AnyRenderer::Native(renderer) = renderer else {
                panic!("expected native renderer")
            };
            let buffer = renderer
                .import_memory(&[0, 0, 255, 255], Fourcc::Argb8888, (1, 1).into(), false)
                .unwrap();
            let vertices: Vec<_> = [[0., 0.], [0., 1.], [1., 1.], [0., 0.], [1., 1.], [1., 0.]]
                .map(|position| MeshVertex { position, uv: position, local: position })
                .to_vec();
            let plane = (f64::from(width), f64::from(height)).into();
            let mesh = MeshRenderElement::new_vulkan(
                Id::new(),
                Default::default(),
                buffer,
                (1., 1.).into(),
                Rectangle::from_size(plane),
                vertices,
                1.,
                Kind::Unspecified,
            )
            .with_corner_radius(radius, plane);
            let image = render_to_vec(
                renderer,
                (width, height).into(),
                1.0.into(),
                Transform::Normal,
                Fourcc::Abgr8888,
                std::iter::once(mesh),
            )
            .unwrap();
            (image, width as usize)
        })
        .unwrap()
}

#[test]
fn native_mesh_corner_radius_masks_the_quad_corners() {
    let Some(mut f) = native_fixture() else {
        eprintln!("SKIP: no Vulkan test node");
        return;
    };
    let (image, width) = render_native_solid_mesh_quad(&mut f, 64, 64, 16.);
    let pixel = |x: usize, y: usize| {
        let offset = (y * width + x) * 4;
        image[offset..offset + 4].to_vec()
    };
    assert_eq!(pixel(0, 0)[3], 0, "the rounded corner is transparent");
    assert!(pixel(32, 32)[3] > 250, "the centre is opaque");
    let (square, _) = render_native_solid_mesh_quad(&mut f, 64, 64, 0.);
    assert!(square[3] > 250, "radius zero must not mask corners");
}

#[test]
fn native_mesh_push_constants_match_shader_layout() {
    use crate::render_helpers::vulkan::pipeline::MeshPushConstants;
    let pc = MeshPushConstants {
        quad_size: [64., 64.],
        corner_radius: 16.,
        ..Default::default()
    };
    assert_eq!(std::mem::offset_of!(MeshPushConstants, quad_size), 80);
    assert_eq!(std::mem::offset_of!(MeshPushConstants, corner_radius), 88);
    assert_eq!(std::mem::size_of_val(&pc), 92);
}
