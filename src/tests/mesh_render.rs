use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::{Id, Kind};
use smithay::backend::renderer::ImportMem;
use smithay::utils::{Rectangle, Transform};

use super::Fixture;
use crate::render_helpers::mesh::{MeshRenderElement, MeshVertex};
use crate::render_helpers::render_to_vec;

fn render_solid_mesh_quad(width: i32, height: i32, radius: f32) -> (Vec<u8>, usize) {
    let mut f = Fixture::new();
    f.init_gles_renderer();
    f.clarion_state().backend.headless().with_primary_renderer(|renderer| {
        let buffer = renderer
            .import_memory(&[0, 0, 255, 255], Fourcc::Argb8888, (1, 1).into(), false)
            .unwrap();
        let vertices: Vec<_> = [[0., 0.], [0., 1.], [1., 1.], [0., 0.], [1., 1.], [1., 0.]]
            .map(|position| MeshVertex { position, uv: position })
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
