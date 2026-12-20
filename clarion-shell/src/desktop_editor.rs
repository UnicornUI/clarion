// SPDX-License-Identifier: GPL-3.0-or-later
//! The floating name editor for a desktop icon.
//!
//! Renaming and creating a desktop item needs a text field that owns the
//! keyboard. The desktop itself is a `KeyboardInteractivity::OnDemand` layer
//! surface, so it cannot take focus on its own; this overlay is `Exclusive`
//! (like the context menu) and renders only a small card with an arrow that
//! points at the icon. The desktop entity remains the owner of the pending
//! rename/new state and performs the actual action.
use gpui::prelude::*;
use gpui::*;

use crate::desktop::DesktopView;
use crate::input::TextInput;
use crate::preferences::SurfaceAppearance;

const CARD_WIDTH: f32 = 320.;
const CARD_HEIGHT: f32 = 56.;
const CARD_RADIUS: f32 = 16.;
const CARD_PADDING: f32 = 11.;
const FIELD_HEIGHT: f32 = 34.;
const FIELD_RADIUS: f32 = 9.;
const ARROW_WIDTH: f32 = 18.;
const ARROW_HEIGHT: f32 = 10.;
/// Space between the icon artwork and the arrow tip.
const GAP: f32 = 4.;

/// Screen-space rectangles of the card and its arrow.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Popover {
    card: Bounds<Pixels>,
    arrow: Bounds<Pixels>,
    above: bool,
}

/// Place the card beside `anchor` (the icon artwork, not the whole tile). The
/// card prefers the space below and flips above when the output edge is close;
/// the arrow always points at the icon while staying inside the card's arc.
fn popover(anchor: Bounds<Pixels>, viewport: Size<Pixels>, reserved: [f32; 4]) -> Popover {
    let [top, bottom, left, right] = reserved;
    let min_x = left + 8.;
    let max_x = (f32::from(viewport.width) - right - 8.).max(min_x + 1.);
    let min_y = top + 8.;
    let max_y = (f32::from(viewport.height) - bottom - 8.).max(min_y + 1.);
    let width = CARD_WIDTH.min((max_x - min_x).max(160.));
    let height = CARD_HEIGHT;
    let center = f32::from(anchor.center().x);
    let x = (center - width / 2.).clamp(min_x, (max_x - width).max(min_x));
    let below = f32::from(anchor.bottom()) + GAP + ARROW_HEIGHT;
    let above = f32::from(anchor.top()) - GAP - ARROW_HEIGHT - height;
    let place_above = below + height > max_y && above >= min_y;
    let y = if place_above { above } else { below }
        .clamp(min_y, (max_y - height).max(min_y));
    let card = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    let arrow_center = center.clamp(x + 16., x + width - 16.);
    let arrow_y = if place_above {
        y + height
    } else {
        y - ARROW_HEIGHT
    };
    let arrow = Bounds::new(
        point(px(arrow_center - ARROW_WIDTH / 2.), px(arrow_y)),
        size(px(ARROW_WIDTH), px(ARROW_HEIGHT)),
    );
    Popover {
        card,
        arrow,
        above: place_above,
    }
}

pub(crate) struct DesktopEditorView {
    desktop: WindowHandle<DesktopView>,
    input: Entity<TextInput>,
    anchor: Bounds<Pixels>,
    width: f32,
    height: f32,
    reserved: [f32; 4],
    appearance: SurfaceAppearance,
    accent: Hsla,
    focus: FocusHandle,
    /// The frost region currently requested from the compositor.
    glass: Option<Vec<Bounds<Pixels>>>,
}

impl DesktopEditorView {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        desktop: WindowHandle<DesktopView>,
        input: Entity<TextInput>,
        anchor: Bounds<Pixels>,
        width: f32,
        height: f32,
        reserved: [f32; 4],
        appearance: SurfaceAppearance,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            desktop,
            input,
            anchor,
            width,
            height,
            reserved,
            appearance,
            accent,
            focus: cx.focus_handle(),
            glass: None,
        }
    }

    fn layout(&self) -> Popover {
        popover(
            self.anchor,
            size(px(self.width), px(self.height)),
            self.reserved,
        )
    }

    /// Commit through the desktop entity. A refused name (empty, invalid) stays
    /// in the field with its notice; the desktop decides by keeping its pending
    /// state.
    fn submit(&self, cx: &mut Context<Self>) {
        let desktop = self.desktop;
        let _ = desktop.update(cx, |desktop, window, cx| desktop.activate(window, cx));
    }

    fn cancel(&self, cx: &mut Context<Self>) {
        let desktop = self.desktop;
        let _ = desktop.update(cx, |desktop, window, cx| desktop.cancel(window, cx));
    }

    fn field(&self, focused: bool) -> AnyElement {
        let appearance = self.appearance;
        let accent = self.accent;
        let line = if focused {
            accent.opacity(0.55)
        } else {
            menu_line(appearance)
        };
        let fill = if appearance.dark {
            rgba(0xffffff14)
        } else {
            rgba(0x0000000d)
        };
        div()
            .debug_selector(|| "desktop-editor-field".into())
            .w_full()
            .h(px(FIELD_HEIGHT))
            .flex()
            .items_center()
            .rounded(px(FIELD_RADIUS))
            .bg(fill)
            .border_1()
            .border_color(line)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.input.clone())
            .into_any_element()
    }
}

fn menu_line(appearance: SurfaceAppearance) -> Hsla {
    Hsla::from(rgb(if appearance.dark { 0xd9e3ff } else { 0x355578 }))
        .opacity(0.12 + 0.06 * appearance.frost.clamp(0., 1.))
}

impl Render for DesktopEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.layout();
        let appearance = self.appearance;
        let accent = self.accent;
        let surface = SurfaceAppearance {
            ..appearance
        };
        let card_fill = crate::desktop_menu::MenuColors::new(surface, accent).surface();
        let text = crate::desktop_menu::MenuColors::new(surface, accent).text();
        let arrow = layout.arrow;
        let card = layout.card;
        let above = layout.above;

        // Frost exactly the painted card plus the arrow's box; the compositor
        // blurs what lies behind this transparent overlay.
        let desired = (appearance.frost > 0.01).then(|| {
            let mut regions = crate::view::rounded_region(
                f32::from(card.size.width),
                f32::from(card.size.height),
                CARD_RADIUS,
            );
            for region in &mut regions {
                region.origin.x += card.origin.x;
                region.origin.y += card.origin.y;
            }
            regions.push(arrow);
            regions
        });
        if self.glass != desired {
            if appearance.frost > 0.01 {
                window.set_glass_region(Some(&desired.clone().unwrap_or_default()));
                window.set_background_appearance(WindowBackgroundAppearance::Blurred);
            } else {
                window.set_glass_region(Some(&[]));
                window.set_background_appearance(WindowBackgroundAppearance::Transparent);
            }
            self.glass = desired;
        }

        let backdrop = div()
            .id("desktop-editor-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000001))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.cancel(cx)),
            );

        let field = self.field(self.input.read(cx).focused(window));
        let popover = div()
            .id("desktop-editor-popover")
            .debug_selector(|| "desktop-editor-popover".into())
            .absolute()
            .left(card.origin.x)
            .top(card.origin.y)
            .w(card.size.width)
            .h(card.size.height)
            .rounded(px(CARD_RADIUS))
            .bg(card_fill)
            .text_color(text)
            .shadow(vec![BoxShadow {
                inset: false,
                color: crate::desktop_menu::MenuColors::new(surface, accent).shadow(),
                offset: point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
            }])
            .px(px(CARD_PADDING))
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(field);

        let triangle = div()
            .debug_selector(|| "desktop-editor-arrow".into())
            .absolute()
            .left(arrow.origin.x)
            .top(arrow.origin.y)
            .w(arrow.size.width)
            .h(arrow.size.height)
            .child(canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let width = f32::from(bounds.size.width);
                    let height = f32::from(bounds.size.height);
                    let mut path = PathBuilder::fill();
                    if above {
                        path.move_to(bounds.origin);
                        path.line_to(bounds.origin + point(px(width), px(0.)));
                        path.line_to(bounds.origin + point(px(width / 2.), px(height)));
                    } else {
                        path.move_to(bounds.origin + point(px(width / 2.), px(0.)));
                        path.line_to(bounds.origin + point(px(width), px(height)));
                        path.line_to(bounds.origin + point(px(0.), px(height)));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, card_fill);
                    }
                },
            )
            .size_full());

        div()
            .id("desktop-editor-layer")
            .size_full()
            .key_context("ClarionDesktopEditor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    // Consume both keys so the IME never inserts a newline into
                    // the single-line field (a real Enter also carries "\n").
                    "enter" => {
                        cx.stop_propagation();
                        this.submit(cx);
                    }
                    "escape" => {
                        cx.stop_propagation();
                        this.cancel(cx);
                    }
                    _ => {}
                }
            }))
            .child(backdrop)
            .child(triangle)
            .child(popover)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_card_sits_below_the_icon_with_the_arrow_between_them() {
        let anchor = Bounds::new(point(px(700.), px(200.)), size(px(104.), px(64.)));
        let layout = popover(anchor, size(px(1280.), px(1024.)), [0.; 4]);
        assert!(!layout.above);
        assert!(layout.card.top() >= anchor.bottom());
        assert_eq!(layout.arrow.bottom(), layout.card.top());
        assert!(layout.arrow.center().x > layout.card.left());
        assert!(layout.arrow.center().x < layout.card.right());
    }

    #[::core::prelude::v1::test]
    fn the_card_flips_above_the_last_row_and_clamps_to_the_output() {
        let anchor = Bounds::new(point(px(1200.), px(960.)), size(px(104.), px(64.)));
        let layout = popover(anchor, size(px(1280.), px(1024.)), [28., 78., 0., 0.]);
        assert!(layout.above);
        assert!(layout.card.bottom() <= anchor.top());
        assert_eq!(layout.arrow.top(), layout.card.bottom());
        assert!(layout.card.right() <= px(1280. - 8.));
        assert!(layout.card.bottom() <= px(1024. - 78. - 8.));
    }
}
