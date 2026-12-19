//! macOS-style Stage Manager rail.
//!
//! The rail is a floating, compositor-owned strip on the left edge of an
//! output. It stays hidden until the pointer approaches the edge, then slides
//! out with one card per inactive workspace. Each card previews all windows in
//! that workspace; clicking it switches workspaces.
//!
//! Nothing here transforms window geometry: the active workspace keeps its
//! ordinary tiling composition at real size, so client input stays pixel-exact.
//!
//! The implementation is split by responsibility:
//! - `rail`: the tuning table, reveal cascade and stack/ring geometry;
//! - `mesh`: the pure card projection;
//! - `render`: live card textures, part caching and the mesh render path;
//! - `tests`: geometry checks that need no GPU or compositor state.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use clarion_config::BlockOutFrom;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::animation::{Animation, Clock, Curve};
use crate::layout::{Layout, LayoutElement};
use crate::window::Mapped;
use crate::render_helpers::RenderTarget;

use rail::{grow, rail_geometry};
use render::{AppIconCache, PartKey, PartTexture, QuadKind};

mod mesh;
mod rail;
mod render;
#[cfg(test)]
mod tests;

pub use rail::StageRailTuning;
pub(crate) use render::StageRailRenderElement;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CardPrivacy {
    Normal,
    Fill,
    Hide,
}

pub(crate) fn card_privacy(rule: Option<BlockOutFrom>, target: RenderTarget) -> CardPrivacy {
    if target.should_hide(rule) {
        CardPrivacy::Hide
    } else if target.should_block_out(rule) {
        CardPrivacy::Fill
    } else {
        CardPrivacy::Normal
    }
}

fn resolved_card_front(focused: Option<u64>, members: &[u64]) -> Option<u64> {
    focused.filter(|id| members.contains(id)).or_else(|| members.first().copied())
}

/// Privacy for a card whose front is `focused` when it is a member, else the
/// first member; `rule` returns the window's block-out rule (None if the
/// window is gone).
pub(crate) fn resolved_card_privacy(
    focused: Option<u64>,
    members: &[u64],
    rule: impl Fn(u64) -> Option<clarion_config::BlockOutFrom>,
) -> CardPrivacy {
    resolved_card_front(focused, members)
        .map(|front| card_privacy(rule(front), RenderTarget::ScreenCapture))
        .unwrap_or(CardPrivacy::Normal)
}

const WORKSPACE_CARD_KEY: u64 = 1 << 63;
/// The outgoing flight moves slowly while shrinking to this fraction of the
/// rail card; the last 20% of the size change then gets the fast approach.
const WORKSPACE_FLIGHT_PHASE: f64 = 0.7;
const WORKSPACE_FLIGHT_OVERSHOOT: f64 = 1.2;
/// The rail settles in the first half of the window flight so the last beat
/// contains only the window approaching a stationary card.
const WORKSPACE_REFLOW_SHARE: f64 = 0.5;
/// Linear fraction of the flight after which an outgoing window is considered
/// landed: its pose is snapped to the target and the receiving card takes over
/// on the same frame. The remaining error at this point is a few pixels, so the
/// snap is invisible and the card never appears before the window.
const WORKSPACE_LANDING_HANDOFF: f64 = 0.985;

/// Share of the outgoing flight over which the icon row fades in while it
/// rides the window. By the time the window becomes the card the row is
/// already fully visible at the card slot.
const WORKSPACE_ICON_APPEAR_SHARE: f64 = 0.3;

/// Texture-key namespace for the plate layers that trail a grouped collect
/// flight behind the focused window. Every plate of one flight shares this
/// key (and therefore one cached plate texture), because they are identical.
const WORKSPACE_PLATE_KEY: u64 = 1 << 61;

/// How far the plates trail behind the front card mid-flight, as a fraction of
/// the card size. The trail follows a sine over the flight, so the plates are
/// exactly behind the front at the start and exactly on their slots at the end.
const WORKSPACE_PLATE_TRAIL: f64 = 0.22;

/// Linear share of the flight over which the plates settle from the trail onto
/// the card's own plate offsets.
const WORKSPACE_PLATE_SETTLE: f64 = 0.4;

/// Linear share at which the settles ends. It is before the landing handoff so
/// the plates are already at the card's offsets on the swap frame.
const WORKSPACE_PLATE_SETTLE_END: f64 = 0.94;

/// Ghost opacity multiplier at the start of the trail; it reaches 1 (the
/// card's own plate) at the handoff. The plates themselves are half
/// transparent, so the trail reads as roughly the card's plate opacity.
const WORKSPACE_PLATE_ALPHA: f64 = 0.8;

/// Multiple of the rail card content at which a collect flight switches its
/// offscreen texture from window size to card scale. From there the baked
/// corner radius is animated so the corners reach the card's radius exactly at
/// the handoff instead of snapping in the swap frame.
const WORKSPACE_CARD_TEXTURE_SCALE: f64 = 1.5;

/// The window-content rect inside a rail card slot, matching the offscreen card
/// texture's letterbox fit. Flights use it as their endpoint so the window ends
/// exactly where the card draws its content instead of at the card outline.
pub(crate) fn card_content_rect(
    card: Rectangle<f64, Logical>,
    window: Size<f64, Logical>,
) -> Rectangle<f64, Logical> {
    if card.size.w < 1. || card.size.h < 1. || window.w < 1. || window.h < 1. {
        return card;
    }
    let fit = (card.size.w / window.w).min(card.size.h / window.h).max(0.01);
    let content = Size::from((window.w * fit, window.h * fit));
    Rectangle::new(
        card.loc
            + Point::from((
                (card.size.w - content.w) / 2.,
                (card.size.h - content.h) / 2.,
            )),
        content,
    )
}

/// Screen rect where a card draws its content. The card mesh hinges on the
/// slot's left edge, so a content rect at the raw slot offset lands shifted by
/// `m * (1 - cos(angle))` (and the shear). Flights end at this projected rect,
/// which makes the flying window (and its plates) coincide with the static card
/// instead of leaving a visible seam at the handoff.
pub(crate) fn projected_content_rect(
    slot: Rectangle<f64, Logical>,
    content: Rectangle<f64, Logical>,
    angle: f64,
    shear: f64,
) -> Rectangle<f64, Logical> {
    let margin = content.loc - slot.loc;
    Rectangle::new(
        Point::from((
            slot.loc.x + margin.x * angle.cos(),
            slot.loc.y + margin.y + margin.x * angle.sin() * shear,
        )),
        content.size,
    )
}

fn workspace_card_key(id: u64) -> u64 {
    WORKSPACE_CARD_KEY | id
}

/// How many cards one grouped rail card draws: the focused window plus two
/// plates behind it.
pub(crate) const STACK_CARDS: usize = 3;

/// Layout of the stacked cards inside a grouped rail card, in slot
/// coordinates. The front card is the focused window fitted into the slot;
/// the plates trail down and right behind it. The offscreen card texture and
/// the collect flight both use this so the flight lands on the plates.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StackLayout {
    /// Size of one stacked card.
    pub(crate) card: Size<f64, Logical>,
    /// Top-left of the front card inside the slot.
    pub(crate) start: Point<f64, Logical>,
    /// Offset between two stacked cards.
    pub(crate) step: Point<f64, Logical>,
    /// Number of stacked cards, capped at [`STACK_CARDS`].
    pub(crate) count: usize,
}

impl StackLayout {
    /// The stacked card at `index` (0 is the front).
    pub(crate) fn card_rect(&self, index: usize) -> Rectangle<f64, Logical> {
        Rectangle::new(self.start + self.step.upscale(index as f64), self.card)
    }
}

/// Lay out the stack inside `slot` around a `window`-sized front card. A
/// missing window size falls back to the inset placeholder the card uses when
/// the focused window is gone.
pub(crate) fn stack_layout(
    slot: Size<f64, Logical>,
    window: Size<f64, Logical>,
    members: usize,
) -> Option<StackLayout> {
    if slot.w < 1. || slot.h < 1. {
        return None;
    }
    let count = members.clamp(1, STACK_CARDS);
    let card = if window.w >= 1. && window.h >= 1. {
        let fit = (slot.w / window.w).min(slot.h / window.h).max(0.01);
        Size::from((window.w * fit, window.h * fit))
    } else {
        Size::from((slot.w * 0.92, slot.h * 0.92))
    };
    if card.w < 1. || card.h < 1. {
        return None;
    }
    let last = count.saturating_sub(1) as f64;
    let step = if count <= 1 {
        Point::from((0., 0.))
    } else {
        Point::from((
            ((slot.w - card.w) / last).min(card.w * 0.12),
            ((slot.h - card.h) / last).min(card.h * 0.18),
        ))
    };
    let start = Point::from((
        (slot.w - card.w - step.x * last) / 2.,
        (slot.h - card.h - step.y * last) / 2.,
    ));
    Some(StackLayout {
        card,
        start,
        step,
        count,
    })
}

/// The front window's unprojected rect in the card plane.
pub(crate) fn card_window_rect(
    slot: Size<f64, Logical>,
    window: Size<f64, Logical>,
    members: usize,
) -> Option<Rectangle<f64, Logical>> {
    if members == 0 || window.w < 1. || window.h < 1. {
        return None;
    }
    stack_layout(slot, window, members).map(|layout| layout.card_rect(0))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CardParts {
    pub(crate) drop_target: Option<Rectangle<f64, Logical>>,
    pub(crate) front_plate: Option<Rectangle<f64, Logical>>,
    pub(crate) plates: Vec<Rectangle<f64, Logical>>,
    pub(crate) placeholder: Option<Rectangle<f64, Logical>>,
}

pub(crate) fn card_parts(
    slot: Size<f64, Logical>,
    window: Size<f64, Logical>,
    members: usize,
    drop_target: bool,
) -> CardParts {
    let Some(layout) = stack_layout(slot, window, members) else {
        return CardParts::default();
    };
    CardParts {
        drop_target: drop_target.then(|| Rectangle::from_size(slot)),
        front_plate: (members >= 2).then(|| layout.card_rect(0)),
        plates: (1..layout.count)
            .filter(|_| members >= 2)
            .map(|index| layout.card_rect(index))
            .collect(),
        placeholder: (members == 0).then(|| Rectangle::from_size(slot)),
    }
}

/// One clickable workspace preview, already positioned for the current reveal.
#[derive(Debug, Clone)]
pub(crate) struct StageRailCard {
    /// Texture key. Workspace cards live in a separate high-bit namespace from
    /// window flight cards so the two cannot share a cached texture.
    pub(crate) core_id: u64,
    /// Workspace represented by this card; None for a window flight card.
    pub(crate) workspace: Option<u64>,
    /// Live windows previewed inside this workspace card.
    pub(crate) members: Vec<u64>,
    /// The member whose window content is rendered into the card texture.
    /// The remaining members are cheap stacking plates, so the card cost does
    /// not grow with the window count.
    pub(crate) front: Option<u64>,
    /// Privacy policy for the preview content, evaluated with screen-capture semantics.
    pub(crate) privacy: CardPrivacy,
    /// Raster reference size. Hover lift grows only the mesh quad.
    pub(crate) texture_size: Size<f64, Logical>,
    /// Card slot in output coordinates, after the perspective mesh is applied.
    pub(crate) geometry: Rectangle<f64, Logical>,
    /// Rotation around the vertical axis, in radians: 0 faces the viewer,
    /// positive/negative values turn the card into the screen, ±π/2 is edge-on.
    pub(crate) angle: f64,
    /// Fade applied when the card crosses the scrolling viewport edge.
    pub(crate) alpha: f32,
    /// A window drag is currently over this workspace card.
    pub(crate) drop_target: bool,
    pub(crate) interactive: bool,
    /// A plate layer trailing behind the focused window during a collect
    /// flight. Plates sort behind the front card and ahead of the rail.
    pub(crate) plate: bool,
    /// Corner radius used by the card mask. Rail cards use the
    /// tuning radius; a collect flight animates it while its texture switches
    /// to card scale so the corners match at the handoff.
    pub(crate) texture_radius: f64,
}

/// Owned, per-frame description of the rail for one output.
#[derive(Debug, Clone, Default)]
pub(crate) struct StageRailPlan {
    pub(crate) alpha: f32,
    pub(crate) cards: Vec<StageRailCard>,
    /// Screen-space icon rows. They are never attached to a flying card: a
    /// workspace swap only fades them at their rail slots.
    pub(crate) icon_cards: Vec<StageRailIconCard>,
    /// Whether the periodic offscreen refresh may run this frame. Scrolling
    /// and reveal animations reuse the cached card textures; forcing a
    /// 100ms redraw of every visible window is what makes a long strip hitch.
    #[allow(dead_code)] // Retained until the flight texture fields are removed in Task 7.
    pub(crate) refresh_textures: bool,
}

impl StageRailPlan {
    pub(crate) fn is_empty(&self) -> bool {
        self.alpha <= 0.01 || self.cards.is_empty()
    }
}

/// One inactive workspace as the rail plan sees it: the source for the
/// workspace card and its focused window.
struct PlannedWorkspace {
    id: u64,
    size: Size<f64, Logical>,
    members: Vec<u64>,
    focused: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct StageRailIconCard {
    pub(crate) members: Vec<u64>,
    pub(crate) geometry: Rectangle<f64, Logical>,
    /// Card rotation, so the icon row can follow the projected bottom edge
    /// instead of staying a flat horizontal line.
    pub(crate) angle: f64,
    pub(crate) alpha: f32,
}

#[derive(Debug)]
struct WorkspaceFlight {
    core_id: u64,
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    from_angle: f64,
    to_angle: f64,
    incoming: bool,
    /// Outgoing flights follow their workspace card while the rail reflows.
    workspace: Option<u64>,
    /// An interrupted flight on its way back to where it came from. Returns
    /// interpolate monotonically (no collect overshoot) and end at the window
    /// or card content rect instead of handing off to a rail card.
    returning: bool,
    /// The workspace members whose icon row rides a returning flight.
    members: Vec<u64>,
    /// Keep the interrupted flight's texture so the return does not render a
    /// second offscreen card.
    texture_size: Option<Size<f64, Logical>>,
}

fn lerp_rect(
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    t: f64,
) -> Rectangle<f64, Logical> {
    Rectangle::new(
        from.loc + (to.loc - from.loc).upscale(t),
        Size::from((
            from.size.w + (to.size.w - from.size.w) * t,
            from.size.h + (to.size.h - from.size.h) * t,
        )),
    )
}

/// Fraction of the window used as the flight pivot. The window shrinks around
/// a point slightly left of its centre, so it reads as shrinking in place
/// before the card travels left into the rail instead of collapsing into its
/// top-left corner.
const FLIGHT_PIVOT_X: f64 = 0.4;
const FLIGHT_PIVOT_Y: f64 = 0.5;

fn flight_pivot(rect: Rectangle<f64, Logical>) -> Point<f64, Logical> {
    Point::from((
        rect.loc.x + rect.size.w * FLIGHT_PIVOT_X,
        rect.loc.y + rect.size.h * FLIGHT_PIVOT_Y,
    ))
}

/// Smooth arc between the two pivots. The pivot moves slowly during the shrink
/// (`progress^3`) and accelerates while the size approaches the card; the
/// perpendicular control offset keeps the path curved instead of a straight
/// line to the rail.
fn flight_pivot_path(
    from: Point<f64, Logical>,
    to: Point<f64, Logical>,
    progress: f64,
) -> Point<f64, Logical> {
    let movement = progress.powi(3);
    let delta = to - from;
    let distance = delta.x.hypot(delta.y);
    let bow = (distance * 0.10).clamp(0., 32.);
    let (perp_x, perp_y) = if distance > 0.001 {
        (-delta.y / distance, delta.x / distance)
    } else {
        (0., 0.)
    };
    let control: Point<f64, Logical> = Point::from((
        (from.x + to.x) / 2. + perp_x * bow,
        (from.y + to.y) / 2. + perp_y * bow,
    ));
    let one = 1. - movement;
    Point::from((
        one * one * from.x + 2. * one * movement * control.x + movement * movement * to.x,
        one * one * from.y + 2. * one * movement * control.y + movement * movement * to.y,
    ))
}

fn outgoing_pose(
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    from_angle: f64,
    to_angle: f64,
    progress: f64,
) -> (Rectangle<f64, Logical>, f64) {
    let progress = progress.clamp(0., 1.);
    // Position starts slowly and accelerates into the rail; the size crosses
    // the 120% threshold at `WORKSPACE_FLIGHT_PHASE`, where the remaining 20%
    // takes the final 30% of the duration. The pivot follows a curved path
    // from the window's middle-left to the card, so the shrink drifts left
    // slowly and then sweeps into the target instead of collapsing in place
    // or following a straight line.
    let movement = progress.powi(3);
    let size = if progress < WORKSPACE_FLIGHT_PHASE {
        let p = progress / WORKSPACE_FLIGHT_PHASE;
        Size::from((
            from.size.w + (to.size.w * WORKSPACE_FLIGHT_OVERSHOOT - from.size.w) * p,
            from.size.h + (to.size.h * WORKSPACE_FLIGHT_OVERSHOOT - from.size.h) * p,
        ))
    } else {
        let p = (progress - WORKSPACE_FLIGHT_PHASE) / (1. - WORKSPACE_FLIGHT_PHASE);
        Size::from((
            to.size.w * WORKSPACE_FLIGHT_OVERSHOOT
                + (to.size.w - to.size.w * WORKSPACE_FLIGHT_OVERSHOOT) * p,
            to.size.h * WORKSPACE_FLIGHT_OVERSHOOT
                + (to.size.h - to.size.h * WORKSPACE_FLIGHT_OVERSHOOT) * p,
        ))
    };
    // Interpolate the pivot, not the top-left corner. Holding the top-left
    // fixed made the window look like it was collapsing into that corner.
    let pivot = flight_pivot_path(flight_pivot(from), flight_pivot(to), progress);
    let loc = Point::from((
        pivot.x - size.w * FLIGHT_PIVOT_X,
        pivot.y - size.h * FLIGHT_PIVOT_Y,
    ));
    (
        Rectangle::new(loc, size),
        from_angle + (to_angle - from_angle) * movement,
    )
}

fn flight_pose(flight: &WorkspaceFlight, t: f64) -> (Rectangle<f64, Logical>, f64) {
    let t = t.clamp(0., 1.);
    if flight.incoming {
        // The restore is the outgoing flight played backwards: the card
        // approaches quickly while growing through 100% → 120%, then grows
        // the rest of the way slowly on arrival.
        return outgoing_pose(
            flight.to,
            flight.from,
            flight.to_angle,
            flight.from_angle,
            1. - t,
        );
    }
    outgoing_pose(
        flight.from,
        flight.to,
        flight.from_angle,
        flight.to_angle,
        t,
    )
}

/// Pose of an interrupted flight returning to where it came from. Unlike the
/// collect path there is no 1.2x overshoot: the window grows or shrinks
/// monotonically and settles at the destination with zero velocity.
fn return_pose(flight: &WorkspaceFlight, t: f64) -> (Rectangle<f64, Logical>, f64) {
    let t = t.clamp(0., 1.);
    let ease = t * t * (3. - 2. * t);
    (
        lerp_rect(flight.from, flight.to, ease),
        flight.from_angle + (flight.to_angle - flight.from_angle) * ease,
    )
}

/// Whether an outgoing flight has reached the rail card: its window content is
/// already at the card's content rect, so the flight can hand off to the card
/// without the card appearing earlier.
fn flight_landed(flight: &WorkspaceFlight, t: f64, linear_t: f64) -> bool {
    if flight.incoming || flight.returning {
        return false;
    }
    if linear_t >= WORKSPACE_LANDING_HANDOFF {
        return true;
    }
    let (pose, _) = flight_pose(flight, t);
    (pose.loc.x - flight.to.loc.x).abs() <= 1.
        && (pose.loc.y - flight.to.loc.y).abs() <= 1.
        && (pose.size.w - flight.to.size.w).abs() <= 1.
        && (pose.size.h - flight.to.size.h).abs() <= 1.
}

#[derive(Debug)]
struct OutputState {
    reveal: f64,
    target: f64,
    reveal_anim: Option<Animation>,
    /// Wall-clock deadline after which an open strip retracts. The target
    /// stays open until this fires, so crossing an output boundary while the
    /// strip is out does not make it disappear immediately.
    hide_at: Option<Duration>,
    /// Per-card hover flip (0 = turned into the screen, 1 = facing you).
    hover_flips: HashMap<u64, Animation>,
    /// Per-card hover lift, 0 = resting in its slot, 1 = fully lifted.
    hover_lifts: HashMap<u64, Animation>,
    /// Last computed geometry, used for hit testing between frames.
    cards: Vec<StageRailCard>,
    rail_right: f64,
    hover: Option<u64>,
    /// Workspace card currently under a dragged window.
    drop_target: Option<u64>,
    /// Windows flying between the stage and the rail during a workspace swap.
    workspace_flights: Vec<WorkspaceFlight>,
    workspace_swap: Option<Animation>,
    workspace_swap_source: Option<u64>,
    /// Workspace card that started the flight. It fades out while the source
    /// workspace's windows fade; it must not return as a ghost after the
    /// switch either.
    workspace_swap_origin: Option<u64>,
    /// Cards from the rail as it looked before the active workspace changed.
    /// They drive the rail reflow while `workspace_swap` is running.
    reflow_cards: Vec<StageRailCard>,
    /// Newly appearing workspace cards (for example after a drag drops the
    /// last window out of a workspace). Each animation fades and slides the
    /// card in from above the rail.
    card_entries: HashMap<u64, Animation>,

    /// Vertical scroll of an overflowing strip, in logical pixels. `scroll`
    /// is the animated position; `scroll_target` accumulates wheel notches.
    scroll: f64,
    scroll_target: f64,
    scroll_anim: Option<Animation>,
    scrollable: bool,
    scroll_step: f64,
}

impl OutputState {
    fn new() -> Self {
        Self {
            reveal: 0.,
            target: 0.,
            reveal_anim: None,
            hide_at: None,
            hover_flips: HashMap::new(),
            hover_lifts: HashMap::new(),
            cards: Vec::new(),
            rail_right: 0.,
            hover: None,
            drop_target: None,
            workspace_flights: Vec::new(),
            workspace_swap: None,
            workspace_swap_source: None,
            workspace_swap_origin: None,
            reflow_cards: Vec::new(),
            card_entries: HashMap::new(),

            scroll: 0.,
            scroll_target: 0.,
            scroll_anim: None,
            scrollable: false,
            scroll_step: 64.,
        }
    }
}

#[derive(Debug)]
pub struct StageManagerUi {
    clock: Clock,
    /// Look and timing of the rail, kept together so it can be swapped
    /// without touching the state machine.
    tuning: StageRailTuning,
    /// When true (animations disabled), transitions snap to their target.
    instant: bool,
    outputs: RefCell<HashMap<Output, OutputState>>,
    part_textures: RefCell<HashMap<PartKey, PartTexture>>,
    part_frame: Cell<u64>,
    quad_ids: RefCell<HashMap<(u64, QuadKind, Option<u64>, CardPrivacy), smithay::backend::renderer::element::Id>>,
    /// Application badges for grouped rail cards, resolved lazily from the
    /// installed icon theme.
    app_icons: RefCell<AppIconCache>,
}

impl StageManagerUi {
    pub fn new(clock: Clock) -> Self {
        Self::with_tuning(clock, StageRailTuning::default())
    }

    /// Build the rail with an explicit tuning (tests, or a future
    /// preferences page driving the compositor).
    pub fn with_tuning(clock: Clock, tuning: StageRailTuning) -> Self {
        Self {
            clock,
            tuning,
            instant: false,
            outputs: RefCell::new(HashMap::new()),
            part_textures: RefCell::new(HashMap::new()),
            part_frame: Cell::new(0),
            quad_ids: RefCell::new(HashMap::new()),
            app_icons: RefCell::new(AppIconCache::default()),
        }
    }

    /// Change the curve used by the Stage Manager collect/restore flight.
    pub fn set_flight_curve(&mut self, curve: Curve) {
        self.tuning.flight_curve = curve;
    }

    pub fn tuning(&self) -> StageRailTuning {
        self.tuning
    }

    pub fn set_tuning(&mut self, tuning: StageRailTuning) {
        self.tuning = tuning;
    }

    pub fn update_config(&mut self, animations_off: bool) {
        self.instant = animations_off;
        if animations_off {
            let mut outputs = self.outputs.borrow_mut();
            for state in outputs.values_mut() {
                state.reveal = state.target;
                state.reveal_anim = None;
                state.hover_flips.clear();
                state.hover_lifts.clear();
                state.workspace_flights.clear();
                state.workspace_swap = None;
                state.workspace_swap_source = None;
                state.workspace_swap_origin = None;
                state.reflow_cards.clear();
                state.card_entries.clear();
                state.scroll = state.scroll_target;
                state.scroll_anim = None;
            }
        }
    }

    /// Retarget an animation that may already be running. The current velocity
    /// is carried into the new curve, so a reversal (hover sweeping across
    /// cards, reveal changing direction) bends instead of stopping dead and
    /// restarting.
    fn ease_continuous(
        &self,
        from: f64,
        to: f64,
        duration_ms: u64,
        velocity: f64,
    ) -> Option<Animation> {
        (!self.instant && (from - to).abs() > f64::EPSILON).then(|| {
            Animation::continuous_ease(self.clock.clone(), from, to, velocity, duration_ms)
        })
    }

    pub fn remove_output(&mut self, output: &Output) {
        self.outputs.borrow_mut().remove(output);
    }

    /// The pointer moved inside `output`. Returns whether a redraw is needed.
    pub fn pointer_moved(&mut self, output: &Output, pos: Point<f64, Logical>) -> bool {
        let mut outputs = self.outputs.borrow_mut();
        let mut changed = false;
        let now = self.clock.now_unadjusted();
        let delay = Duration::from_millis(self.tuning.hide_delay_ms);
        // Moving the pointer onto another output starts the same hide delay
        // as leaving the strip on this one; the strip stays usable for a
        // moment instead of vanishing as soon as the pointer crosses over.
        for (other, state) in outputs.iter_mut() {
            if other == output {
                continue;
            }
            if state.target != 0. && state.hide_at.is_none() {
                state.hide_at = Some(now + delay);
                changed = true;
            }
            changed |= self.release_hover(state);
        }
        let state = outputs
            .entry(output.clone())
            .or_insert_with(OutputState::new);
        let was_open = state.target > 0.5;
        let should_open = if pos.x <= self.tuning.reveal_px {
            true
        } else if was_open {
            pos.x <= state.rail_right.max(self.tuning.reveal_px) + self.tuning.close_pad
        } else {
            false
        };
        if should_open {
            state.hide_at = None;
        } else if state.hide_at.is_none() && was_open {
            state.hide_at = Some(now + delay);
            changed = true;
        }
        let target = if should_open || state.hide_at.is_some() {
            1.
        } else {
            0.
        };
        if state.target != target {
            state.target = target;
            let velocity = state
                .reveal_anim
                .as_ref()
                .map_or(0., Animation::velocity);
            state.reveal_anim = self
                .ease_continuous(state.reveal, target, self.tuning.reveal_ms, velocity)
                .or_else(|| {
                    // Animations disabled: snap.
                    state.reveal = target;
                    None
                });
            changed = true;
        }
        let hover = state.cards.iter().find_map(|card| {
            card.interactive
                .then(|| self.card_visual(card))
                .filter(|visual| visual.contains(pos))
                .map(|_| card.core_id)
        });
        if state.hover != hover {
            let previous = state.hover;
            state.hover = hover;
            changed = true;
            if !self.instant {
                if let Some(previous) = previous {
                    let from = state
                        .hover_flips
                        .get(&previous)
                        .map(|anim| anim.clamped_value())
                        .unwrap_or(self.tuning.hover_turn);
                    let velocity = state
                        .hover_flips
                        .get(&previous)
                        .map_or(0., Animation::velocity);
                    state.hover_flips.insert(
                        previous,
                        Animation::continuous_ease(
                            self.clock.clone(),
                            from,
                            0.,
                            velocity,
                            self.tuning.hover_ms,
                        ),
                    );
                    let from_lift = state
                        .hover_lifts
                        .get(&previous)
                        .map(|anim| anim.clamped_value())
                        .unwrap_or(1.);
                    let velocity = state
                        .hover_lifts
                        .get(&previous)
                        .map_or(0., Animation::velocity);
                    state.hover_lifts.insert(
                        previous,
                        Animation::continuous_ease(
                            self.clock.clone(),
                            from_lift,
                            0.,
                            velocity,
                            self.tuning.hover_ms,
                        ),
                    );
                }
                if let Some(hover) = hover {
                    let from = state
                        .hover_flips
                        .get(&hover)
                        .map(|anim| anim.clamped_value())
                        .unwrap_or(0.);
                    let velocity = state
                        .hover_flips
                        .get(&hover)
                        .map_or(0., Animation::velocity);
                    state.hover_flips.insert(
                        hover,
                        Animation::continuous_ease(
                            self.clock.clone(),
                            from,
                            self.tuning.hover_turn,
                            velocity,
                            self.tuning.hover_ms,
                        ),
                    );
                    let from_lift = state
                        .hover_lifts
                        .get(&hover)
                        .map(|anim| anim.clamped_value())
                        .unwrap_or(0.);
                    let velocity = state
                        .hover_lifts
                        .get(&hover)
                        .map_or(0., Animation::velocity);
                    state.hover_lifts.insert(
                        hover,
                        Animation::continuous_ease(
                            self.clock.clone(),
                            from_lift,
                            1.,
                            velocity,
                            self.tuning.hover_ms,
                        ),
                    );
                }
            }
        }
        changed
    }

    /// The pointer left every output: close the rails.
    pub fn pointer_left(&mut self) -> bool {
        let mut outputs = self.outputs.borrow_mut();
        let now = self.clock.now_unadjusted();
        let delay = Duration::from_millis(self.tuning.hide_delay_ms);
        let mut changed = false;
        for state in outputs.values_mut() {
            if state.target != 0. && state.hide_at.is_none() {
                state.hide_at = Some(now + delay);
                changed = true;
            }
            changed |= self.release_hover(state);
        }
        changed
    }

    /// Start a retraction whose hide delay has expired. Returns whether a
    /// redraw is needed.
    pub fn tick(&mut self) -> bool {
        let now = self.clock.now_unadjusted();
        let mut outputs = self.outputs.borrow_mut();
        let mut changed = false;
        for state in outputs.values_mut() {
            if state.hide_at.is_some_and(|deadline| now >= deadline) {
                state.hide_at = None;
                if state.target != 0. {
                    state.target = 0.;
                    let velocity = state
                        .reveal_anim
                        .as_ref()
                        .map_or(0., Animation::velocity);
                    state.reveal_anim = self.ease_continuous(
                        state.reveal,
                        0.,
                        self.tuning.reveal_ms,
                        velocity,
                    );
                    if self.instant {
                        state.reveal = 0.;
                    }
                }
                self.release_hover(state);
                changed = true;
            }
        }
        changed
    }

    /// Earliest pending hide deadline in the shared (unadjusted) clock domain.
    pub fn next_hide_deadline(&self) -> Option<Duration> {
        self.outputs
            .borrow()
            .values()
            .filter_map(|state| state.hide_at)
            .min()
    }

    pub fn now_unadjusted(&self) -> Duration {
        self.clock.now_unadjusted()
    }

    pub fn clear_hover(&mut self, output: &Output) -> bool {
        let mut outputs = self.outputs.borrow_mut();
        let Some(state) = outputs.get_mut(output) else {
            return false;
        };
        self.release_hover(state)
    }

    /// Start the smooth return of the currently hovered card. Using the
    /// animation maps keeps the angle and the lift continuous even when the
    /// pointer leaves the output entirely.
    fn release_hover(&self, state: &mut OutputState) -> bool {
        let Some(hovered) = state.hover.take() else {
            return false;
        };
        if !self.instant {
            let angle = state
                .hover_flips
                .get(&hovered)
                .map(|anim| anim.clamped_value())
                .unwrap_or(self.tuning.hover_turn);
            state.hover_flips.insert(
                hovered,
                Animation::ease(
                    self.clock.clone(),
                    angle,
                    0.,
                    0.,
                    self.tuning.hover_ms,
                    Curve::MACOS_EASE_IN_EASE_OUT,
                ),
            );
            let lift = state
                .hover_lifts
                .get(&hovered)
                .map(|anim| anim.clamped_value())
                .unwrap_or(1.);
            state.hover_lifts.insert(
                hovered,
                Animation::ease(
                    self.clock.clone(),
                    lift,
                    0.,
                    0.,
                    self.tuning.hover_ms,
                    Curve::MACOS_EASE_IN_EASE_OUT,
                ),
            );
        }
        true
    }

    pub fn hovered(&self, output: &Output) -> Option<u64> {
        self.outputs
            .borrow()
            .get(output)
            .and_then(|state| state.hover)
    }

    /// Mark the workspace card currently under a dragged window.
    pub fn set_drop_target(&mut self, output: &Output, target: Option<u64>) -> bool {
        let mut outputs = self.outputs.borrow_mut();
        let Some(state) = outputs.get_mut(output) else {
            return false;
        };
        if state.drop_target == target {
            return false;
        }
        state.drop_target = target;
        true
    }

    pub fn clear_drop_targets(&mut self) -> bool {
        let mut outputs = self.outputs.borrow_mut();
        let mut changed = false;
        for state in outputs.values_mut() {
            if state.drop_target.take().is_some() {
                changed = true;
            }
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_workspace_swap(
        &mut self,
        output: &Output,
        outgoing: &[(u64, Rectangle<f64, Logical>)],
        incoming: &[(u64, Rectangle<f64, Logical>)],
        outgoing_card: Rectangle<f64, Logical>,
        outgoing_angle: f64,
        incoming_card: Rectangle<f64, Logical>,
        incoming_angle: f64,
        source: u64,
        previous_cards: &[StageRailCard],
        origin: Option<u64>,
    ) -> bool {
        if self.instant || (outgoing.is_empty() && incoming.is_empty()) {
            return false;
        }
        let mut outputs = self.outputs.borrow_mut();
        let state = outputs
            .entry(output.clone())
            .or_insert_with(OutputState::new);
        state.reflow_cards = previous_cards
            .iter()
            .filter(|card| card.workspace.is_some() && card.interactive)
            .cloned()
            .collect();
        state.card_entries.clear();
        state.workspace_flights.clear();
        for (core_id, from) in outgoing {
            state.workspace_flights.push(WorkspaceFlight {
                core_id: *core_id,
                from: *from,
                to: outgoing_card,
                from_angle: 0.,
                to_angle: outgoing_angle,
                incoming: false,
                workspace: Some(source),
                returning: false,
                members: Vec::new(),
                texture_size: None,
            });
        }
        for (core_id, to) in incoming {
            state.workspace_flights.push(WorkspaceFlight {
                core_id: *core_id,
                from: incoming_card,
                to: *to,
                from_angle: incoming_angle,
                to_angle: 0.,
                incoming: true,
                workspace: None,
                returning: false,
                members: Vec::new(),
                texture_size: None,
            });
        }
        state.workspace_swap_source = Some(source);
        state.workspace_swap_origin = origin;
        state.workspace_swap = Some(Animation::ease(
            self.clock.clone(),
            0.,
            1.,
            0.,
            self.tuning.fly_ms,
            self.tuning.flight_curve,
        ));
        true
    }

    pub fn workspace_swap_finished(&self, output: &Output) -> bool {
        self.outputs
            .borrow()
            .get(output)
            .is_none_or(|state| state.workspace_swap.as_ref().is_none_or(Animation::is_done))
    }

    pub fn cancel_workspace_swap(&mut self, output: &Output) {
        if let Some(state) = self.outputs.borrow_mut().get_mut(output) {
            state.workspace_flights.clear();
            state.workspace_swap = None;
            state.workspace_swap_source = None;
            state.workspace_swap_origin = None;
            state.reflow_cards.clear();
            state.card_entries.clear();
        }
    }

    pub(crate) fn snapshot_cards(&self, output: &Output) -> Vec<StageRailCard> {
        self.outputs
            .borrow()
            .get(output)
            .map_or_else(Vec::new, |state| state.cards.clone())
    }

    /// Whether the strip overflows its viewport and accepts scrolling.
    pub(crate) fn scrollable(&self, output: &Output) -> bool {
        self.outputs
            .borrow()
            .get(output)
            .is_some_and(|state| state.scrollable)
    }

    /// One wheel notch or arrow-key step, in logical pixels.
    pub(crate) fn scroll_step(&self, output: &Output) -> f64 {
        self.outputs
            .borrow()
            .get(output)
            .map(|state| state.scroll_step.max(1.))
            .unwrap_or(64.)
    }

    /// Scroll an overflowing strip. Positive `delta` advances the strip (the
    /// cards move up); the ring wraps at either end. Returns whether the
    /// scroll was accepted.
    pub(crate) fn scroll_by(&self, output: &Output, delta: f64) -> bool {
        if delta == 0. {
            return false;
        }
        let mut outputs = self.outputs.borrow_mut();
        let Some(state) = outputs.get_mut(output) else {
            return false;
        };
        if !state.scrollable {
            return false;
        }
        state.scroll_target += delta;
        if self.instant {
            state.scroll = state.scroll_target;
            state.scroll_anim = None;
        } else {
            let velocity = state.scroll_anim.as_ref().map_or(0., Animation::velocity);
            state.scroll_anim = Some(Animation::ease(
                self.clock.clone(),
                state.scroll,
                state.scroll_target,
                velocity,
                self.tuning.scroll_ms,
                Curve::MACOS_EASE_OUT,
            ));
        }
        true
    }

    /// The rect and resting angle of a card currently shown in the rail.
    pub fn card_pose(
        &self,
        output: &Output,
        core_id: u64,
    ) -> Option<(Rectangle<f64, Logical>, f64)> {
        self.outputs
            .borrow()
            .get(output)?
            .cards
            .iter()
            .find(|card| card.workspace == Some(core_id))
            .map(|card| (card.geometry, card.angle))
    }

    /// The rect of a card currently shown in the rail.
    pub fn card_rect(&self, output: &Output, core_id: u64) -> Option<Rectangle<f64, Logical>> {
        self.card_pose(output, core_id).map(|(rect, _)| rect)
    }

    /// The projected mesh bounds of one card. The slot only covers the window
    /// texture; the sheared corners sit outside it, so hit testing must use the
    /// same projection the renderer draws.
    fn card_visual(&self, card: &StageRailCard) -> Rectangle<f64, Logical> {
        mesh::card_mesh_area(card, self.tuning.shear)
            .map(|(area, _)| area)
            .unwrap_or(card.geometry)
    }

    /// Thumbnail under a position in output coordinates, when the rail is open.
    pub fn card_at(&self, output: &Output, pos: Point<f64, Logical>) -> Option<u64> {
        self.workspace_at(output, pos)
    }

    /// Workspace id under a position in output coordinates, when the rail is
    /// open. A workspace card owns all of its windows, so this is also the
    /// drop target for a window drag.
    pub fn workspace_at(&self, output: &Output, pos: Point<f64, Logical>) -> Option<u64> {
        let outputs = self.outputs.borrow();
        let state = outputs.get(output)?;
        if state.reveal < 0.05 {
            return None;
        }
        state
            .cards
            .iter()
            .find(|card| card.interactive && self.card_visual(card).contains(pos))
            .and_then(|card| card.workspace)
    }

    /// Workspace ids of the transition currently in progress: `(source,
    /// origin)`. `origin` is the clicked workspace for a restore.
    pub(crate) fn swap_workspaces(&self, output: &Output) -> Option<(Option<u64>, Option<u64>)> {
        let outputs = self.outputs.borrow();
        let state = outputs.get(output)?;
        state.workspace_swap.as_ref()?;
        Some((state.workspace_swap_source, state.workspace_swap_origin))
    }

    /// Current pose of the flying window, for reversing a transition.
    pub(crate) fn swap_flight(
        &self,
        output: &Output,
    ) -> Option<(u64, Rectangle<f64, Logical>, f64)> {
        let outputs = self.outputs.borrow();
        let state = outputs.get(output)?;
        let swap = state.workspace_swap.as_ref()?;
        let t = swap.clamped_value().clamp(0., 1.);
        let flight = state
            .workspace_flights
            .iter()
            .find(|flight| !flight.returning && (flight.incoming || flight.workspace.is_some()))?;
        let (pose, angle) = if flight.incoming {
            flight_pose(flight, t)
        } else {
            outgoing_pose(
                flight.from,
                flight.to,
                flight.from_angle,
                flight.to_angle,
                t,
            )
        };
        Some((flight.core_id, pose, angle))
    }

    /// Card under a position while a transition is running. The receiving card
    /// is not interactive yet (it is still hidden), but clicking it cancels the
    /// transition, so hit testing must include it.
    pub(crate) fn swap_workspace_at(
        &self,
        output: &Output,
        pos: Point<f64, Logical>,
    ) -> Option<u64> {
        let outputs = self.outputs.borrow();
        let state = outputs.get(output)?;
        state
            .cards
            .iter()
            .find(|card| card.workspace.is_some() && self.card_visual(card).contains(pos))
            .and_then(|card| card.workspace)
    }

    /// Replace the running transition with a return flight of `core_id` from
    /// the current pose to `to`. The interrupted flight's texture is kept, so
    /// the return does not render a second offscreen card.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reverse_workspace_swap(
        &mut self,
        output: &Output,
        core_id: u64,
        from: Rectangle<f64, Logical>,
        from_angle: f64,
        to: Rectangle<f64, Logical>,
        to_angle: f64,
        members: Vec<u64>,
        duration_ms: u64,
    ) -> bool {
        let mut outputs = self.outputs.borrow_mut();
        let Some(state) = outputs.get_mut(output) else {
            return false;
        };
        let texture_size = state
            .workspace_flights
            .iter()
            .find(|flight| flight.core_id == core_id)
            .map(|flight| {
                flight.texture_size.unwrap_or_else(|| {
                    Size::from((
                        flight.from.size.w.max(flight.to.size.w),
                        flight.from.size.h.max(flight.to.size.h),
                    ))
                })
            })
            .unwrap_or_else(|| {
                Size::from((
                    from.size.w.max(to.size.w),
                    from.size.h.max(to.size.h),
                ))
            });
        state.workspace_flights.clear();
        state.workspace_swap_source = None;
        state.workspace_swap_origin = None;
        state.reflow_cards.clear();
        state.workspace_flights.push(WorkspaceFlight {
            core_id,
            from,
            to,
            from_angle,
            to_angle,
            incoming: false,
            workspace: None,
            returning: true,
            members,
            texture_size: Some(texture_size),
        });
        state.workspace_swap = Some(Animation::ease(
            self.clock.clone(),
            0.,
            1.,
            0.,
            duration_ms,
            self.tuning.flight_curve,
        ));
        true
    }

    /// True when a position belongs to the rail surface, so window hit testing
    /// must not see what is beneath it.
    pub fn covers(&self, output: &Output, pos: Point<f64, Logical>) -> bool {
        let outputs = self.outputs.borrow();
        let Some(state) = outputs.get(output) else {
            return false;
        };
        state.reveal > 0.05 && pos.x <= state.rail_right.max(0.) + self.tuning.inset && pos.x >= 0.
    }

    pub fn reveal_amount(&self, output: &Output) -> f64 {
        self.outputs
            .borrow()
            .get(output)
            .map(|state| state.reveal)
            .unwrap_or(0.)
    }

    /// Build the current workspace rail description for an output.
    pub(crate) fn plan(
        &self,
        output: &Output,
        layout: &Layout<Mapped>,
        instant: bool,
    ) -> StageRailPlan {
        self.plan_workspaces(output, layout, instant, true)
    }

    /// Capture the rail at its settled geometry before a switch starts. Card
    /// entry animations must not distort the outgoing flight's target.
    pub(crate) fn plan_for_switch(
        &self,
        output: &Output,
        layout: &Layout<Mapped>,
        instant: bool,
    ) -> StageRailPlan {
        self.plan_workspaces(output, layout, instant, false)
    }

    fn plan_workspaces(
        &self,
        output: &Output,
        layout: &Layout<Mapped>,
        _instant: bool,
        allow_entries: bool,
    ) -> StageRailPlan {
        if !layout.stage_manager_is_on() {
            return StageRailPlan::default();
        }
        let Some(monitor) = layout.monitor_for_output(output) else {
            return StageRailPlan::default();
        };
        let area = monitor.working_area();
        let workspaces = layout.stage_manager_workspaces(output);
        let windows: Vec<PlannedWorkspace> = workspaces
            .into_iter()
            .filter(|workspace| !workspace.active)
            .map(|workspace| PlannedWorkspace {
                id: workspace.id.get(),
                size: workspace.size,
                members: workspace.members,
                focused: workspace.focused,
            })
            .collect();

        let mut outputs = self.outputs.borrow_mut();
        let state = outputs
            .entry(output.clone())
            .or_insert_with(OutputState::new);

        if let Some(anim) = &state.reveal_anim {
            state.reveal = anim.clamped_value().clamp(0., 1.);
            if anim.is_done() {
                state.reveal_anim = None;
            }
        }
        if let Some(anim) = &state.scroll_anim {
            state.scroll = anim.clamped_value();
            if anim.is_done() {
                state.scroll_anim = None;
                state.scroll_target = state.scroll;
            }
        }
        if state.reveal <= 0.01 && state.reveal_anim.is_none() && state.scroll != 0. {
            state.scroll = 0.;
            state.scroll_target = 0.;
            state.scroll_anim = None;
        }

        let geometry_windows: Vec<(u64, Size<f64, Logical>)> = windows
            .iter()
            .map(|workspace| (workspace.id, workspace.size))
            .collect();
        let geometry = rail_geometry(
            area,
            state.reveal,
            &geometry_windows,
            state.scroll,
            &self.tuning,
        );
        state.scrollable = geometry.scrolling;
        state.scroll_step = geometry.step;
        state.rail_right = geometry.rail_right;

        let resting_angle = self.tuning.resting_angle;
        let preview_privacy = |core_id: Option<u64>| {
            core_id
                .and_then(|core_id| {
                    layout
                        .windows()
                        .find(|(_, mapped)| mapped.core_id() == core_id)
                        .map(|(_, mapped)| {
                            card_privacy(
                                mapped.rules().block_out_from,
                                RenderTarget::ScreenCapture,
                            )
                        })
                })
                .unwrap_or(CardPrivacy::Normal)
        };
        let mut cards = Vec::with_capacity(geometry.cards.len());
        for (id, rect, alpha) in geometry.cards {
            let Some(workspace) = windows.iter().find(|workspace| workspace.id == id) else {
                continue;
            };
            let card_key = workspace_card_key(id);
            let hovered = state.hover == Some(card_key);
            let hover = match state.hover_flips.get(&card_key) {
                Some(anim) => anim.clamped_value().clamp(0., 1.),
                None => {
                    if hovered {
                        self.tuning.hover_turn
                    } else {
                        0.
                    }
                }
            };
            let lift = match state.hover_lifts.get(&card_key) {
                Some(anim) => anim.clamped_value().clamp(0., 1.),
                None => {
                    if hovered {
                        1.
                    } else {
                        0.
                    }
                }
            };
            let card_geometry = if lift > 0.01 {
                grow(rect, self.tuning.hover_lift * lift)
            } else {
                rect
            };
            let front = resolved_card_front(workspace.focused, &workspace.members);
            let privacy = resolved_card_privacy(workspace.focused, &workspace.members, |core_id| {
                layout
                    .windows()
                    .find(|(_, mapped)| mapped.core_id() == core_id)
                    .and_then(|(_, mapped)| mapped.rules().block_out_from)
            });
            cards.push(StageRailCard {
                core_id: card_key,
                workspace: Some(id),
                members: workspace.members.clone(),
                front,
                privacy,
                texture_size: rect.size,
                geometry: card_geometry,
                angle: resting_angle * (1. - hover),
                alpha,
                drop_target: state.drop_target == Some(id),
                interactive: true,
                plate: false,
                texture_radius: self.tuning.radius,
            });
        }
        if allow_entries
            && state.workspace_swap.is_none()
            && state.reveal > 0.9
            && state.reveal_anim.is_none()
        {
            let previous: HashSet<u64> = state
                .cards
                .iter()
                .filter_map(|card| card.workspace.map(|_| card.core_id))
                .collect();
            let top = cards
                .iter()
                .map(|card| card.geometry.loc.y)
                .fold(f64::INFINITY, f64::min);
            for card in &mut cards {
                if !previous.contains(&card.core_id) {
                    state.card_entries.entry(card.core_id).or_insert_with(|| {
                        Animation::ease(
                            self.clock.clone(),
                            0.,
                            1.,
                            0.,
                            self.tuning.reflow_ms,
                            Curve::MACOS_EASE_OUT,
                        )
                    });
                }
                let Some(entry) = state.card_entries.get(&card.core_id) else {
                    continue;
                };
                let t = entry.clamped_value().clamp(0., 1.);
                let start_y = if top.is_finite() {
                    top - card.geometry.size.h - 12.
                } else {
                    card.geometry.loc.y
                };
                card.geometry = lerp_rect(
                    Rectangle::new(
                        Point::from((card.geometry.loc.x, start_y)),
                        card.geometry.size,
                    ),
                    card.geometry,
                    t,
                );
                card.alpha *= t as f32;
            }
            state.card_entries.retain(|key, entry| {
                !entry.is_done()
                    && cards
                        .iter()
                        .any(|card| card.interactive && card.core_id == *key)
            });
        }
        if let Some(swap) = &state.workspace_swap {
            let t = swap.clamped_value().clamp(0., 1.);
            let reflow_t = (t / WORKSPACE_REFLOW_SHARE).clamp(0., 1.);
            let source = state.workspace_swap_source;
            let origin = state.workspace_swap_origin;
            let fade_share = (self.tuning.window_fade_ms as f64 / self.tuning.fly_ms.max(1) as f64)
                .clamp(0.01, 1.);
            let origin_fade = (t / fade_share).clamp(0., 1.);
            let old_cards = &state.reflow_cards;
            let top = cards
                .iter()
                .map(|card| card.geometry.loc.y)
                .fold(f64::INFINITY, f64::min);
            let mut reflowed = Vec::with_capacity(cards.len() + old_cards.len());
            for mut card in cards.drain(..) {
                if origin.is_some_and(|origin| card.workspace == Some(origin)) {
                    // The clicked card is the origin of the incoming flight.
                    // Fade it over the same interval as the outgoing windows
                    // instead of keeping it as a ghost.
                    card.alpha *= (1. - origin_fade) as f32;
                    card.interactive = false;
                    reflowed.push(card);
                    continue;
                }
                if source.is_some_and(|source| card.workspace == Some(source)) {
                    let workspace = card.workspace.unwrap();
                    let outgoing = state
                        .workspace_flights
                        .iter()
                        .find(|flight| flight.workspace == Some(workspace) && !flight.incoming);
                    if let Some(flight) = outgoing {
                        // The flying window itself becomes this card. Keep the
                        // card hidden until the window is at the card's content
                        // rect, then swap in the same frame; the icon row starts
                        // its own short fade from that point.
                        let landed = flight_landed(flight, t, swap.linear_progress());
                        card.alpha = if landed { 1. } else { 0. };
                    } else {
                        // Incoming: this card is the old workspace, which does
                        // not receive a flight. Keep the previous landing fade.
                        let tail = (self.tuning.landing_ms as f64
                            / self.tuning.fly_ms.max(1) as f64)
                            .clamp(0.01, 1.);
                        let linear_t = swap.linear_progress();
                        let landing_t = ((linear_t - (1. - tail)) / tail).clamp(0., 1.);
                        card.alpha =
                            (landing_t * landing_t * (3. - 2. * landing_t)) as f32;
                    }
                    card.interactive = false;
                    reflowed.push(card);
                    continue;
                }
                if let Some(old) = old_cards.iter().find(|old| old.workspace == card.workspace) {
                    card.geometry = lerp_rect(old.geometry, card.geometry, reflow_t);
                    card.angle = old.angle + (card.angle - old.angle) * reflow_t;
                    reflowed.push(card);
                } else {
                    // The workspace that just became inactive enters from
                    // above the top slot; cards below it shift into place.
                    let entry_y = if top.is_finite() {
                        top - card.geometry.size.h - 12.
                    } else {
                        card.geometry.loc.y
                    };
                    let start = Rectangle::new(
                        Point::from((card.geometry.loc.x, entry_y)),
                        card.geometry.size,
                    );
                    card.geometry = lerp_rect(start, card.geometry, reflow_t);
                    card.alpha *= reflow_t as f32;
                    reflowed.push(card);
                }
            }
            for old in old_cards {
                if origin.is_some_and(|origin| old.workspace == Some(origin)) {
                    // The clicked card already faded as the flight origin.
                    continue;
                }
                if reflowed.iter().any(|card| card.workspace == old.workspace) {
                    continue;
                }
                // The clicked workspace card leaves the rail while its
                // windows fly to the stage.
                let mut ghost = old.clone();
                ghost.geometry = Rectangle::new(
                    Point::from((old.geometry.loc.x + 18. * reflow_t, old.geometry.loc.y)),
                    old.geometry.size,
                );
                ghost.alpha *= (1. - reflow_t) as f32;
                ghost.interactive = false;
                reflowed.push(ghost);
            }
            cards = reflowed;
        } else {
            state.workspace_swap_origin = None;
        }
        let mut icon_cards = Vec::new();
        if let Some(swap) = &state.workspace_swap {
            let t = swap.clamped_value().clamp(0., 1.);
            let linear_t = swap.linear_progress();
            for card in &cards {
                let Some(workspace) = card.workspace else {
                    continue;
                };
                let outgoing = state
                    .workspace_flights
                    .iter()
                    .find(|flight| flight.workspace == Some(workspace) && !flight.incoming);
                let (geometry, angle, alpha) = if let Some(flight) = outgoing {
                    if flight_landed(flight, t, linear_t) {
                        (card.geometry, card.angle, 1.)
                    } else {
                        // The row rides the window and fades in during the
                        // approach, so it lands with the card instead of
                        // appearing at the slot.
                        let (pose, angle) = outgoing_pose(
                            flight.from,
                            flight.to,
                            flight.from_angle,
                            flight.to_angle,
                            t,
                        );
                        let appear = (linear_t / WORKSPACE_ICON_APPEAR_SHARE).clamp(0., 1.);
                        let alpha = (appear * appear * (3. - 2. * appear)) as f32;
                        (pose, angle, alpha)
                    }
                } else {
                    (card.geometry, card.angle, card.alpha)
                };
                icon_cards.push(StageRailIconCard {
                    members: card.members.clone(),
                    geometry,
                    angle,
                    alpha,
                });
            }
            for flight in &state.workspace_flights {
                if flight.returning {
                    // The user clicked the card the transition started from:
                    // the same window flies back on the texture it was already
                    // using. Its icon row rides along and fades just before the
                    // window reappears underneath.
                    let (geometry, angle) = return_pose(flight, t);
                    cards.push(StageRailCard {
                        core_id: flight.core_id,
                        workspace: None,
                        members: vec![flight.core_id],
                        front: Some(flight.core_id),
                        privacy: preview_privacy(Some(flight.core_id)),
                        texture_size: geometry.size,
                        geometry,
                        angle,
                        alpha: 1.,
                        drop_target: false,
                        interactive: false,
                        plate: false,
                        texture_radius: self.tuning.radius,
                    });
                    if !flight.members.is_empty() {
                        let fade = ((1. - t) / 0.2).clamp(0., 1.);
                        let fade = (fade * fade * (3. - 2. * fade)) as f32;
                        icon_cards.push(StageRailIconCard {
                            members: flight.members.clone(),
                            geometry,
                            angle,
                            alpha: fade,
                        });
                    }
                    continue;
                }
                let landed = flight_landed(flight, t, linear_t);
                if landed {
                    // The receiving card now draws the same content at the
                    // same rect; keeping the flight card would duplicate it.
                    continue;
                }
                let (geometry, angle) = if flight.incoming {
                    flight_pose(flight, t)
                } else {
                    outgoing_pose(
                        flight.from,
                        flight.to,
                        flight.from_angle,
                        flight.to_angle,
                        t,
                    )
                };
                let mut texture_size = if flight.from.size.w * flight.from.size.h
                    >= flight.to.size.w * flight.to.size.h
                {
                    flight.from.size
                } else {
                    flight.to.size
                };
                let mut texture_radius = self.tuning.radius;
                if !flight.incoming {
                    // Near the card, switch to a card-scale texture and animate
                    // the baked radius: the window corners start at whatever
                    // the window-size texture produced and round out to the
                    // card's radius by the handoff, so the swap frame no longer
                    // flips the corners.
                    if let Some(card) = cards
                        .iter()
                        .find(|card| card.workspace == flight.workspace)
                    {
                        let content = card_content_rect(
                            Rectangle::from_size(card.geometry.size),
                            flight.from.size,
                        );
                        if content.size.w >= 1. && content.size.h >= 1. {
                            let scale = geometry.size.w / content.size.w;
                            if scale <= WORKSPACE_CARD_TEXTURE_SCALE {
                                let fit =
                                    (content.size.w / flight.from.size.w).clamp(0.01, 1.);
                                let start = self.tuning.radius
                                    * WORKSPACE_CARD_TEXTURE_SCALE
                                    * fit;
                                let progress = ((WORKSPACE_CARD_TEXTURE_SCALE - scale)
                                    / (WORKSPACE_CARD_TEXTURE_SCALE - 1.))
                                    .clamp(0., 1.);
                                let progress = progress * progress * (3. - 2. * progress);
                                let target =
                                    start + (self.tuning.radius - start) * progress;
                                texture_size =
                                    content.size.upscale(WORKSPACE_CARD_TEXTURE_SCALE);
                                // Whole-pixel steps keep the texture from being
                                // re-rendered for sub-pixel radius changes on
                                // every flight frame.
                                texture_radius =
                                    target * geometry.size.w / content.size.w;
                            }
                        }
                    }
                }
                let _ = texture_size; // Retain the old flight calculation until Task 7.
                cards.push(StageRailCard {
                    core_id: flight.core_id,
                    workspace: None,
                    members: vec![flight.core_id],
                    front: Some(flight.core_id),
                    privacy: preview_privacy(Some(flight.core_id)),
                    texture_size: geometry.size,
                    geometry,
                    angle,
                    alpha: 1.,
                    drop_target: false,
                    interactive: false,
                    plate: false,
                    texture_radius,
                });
                if flight.incoming {
                    continue;
                }
                // A grouped workspace trails its plates behind the focused
                // window: they share the flight pose, start exactly behind the
                // window, smear out along the motion as ghosts and settle onto
                // the card's own plate offsets right before the handoff.
                let Some(card) = cards
                    .iter()
                    .find(|card| card.workspace == flight.workspace)
                    .cloned()
                else {
                    continue;
                };
                if card.members.len() < 2 {
                    continue;
                }
                let Some(layout) =
                    stack_layout(card.geometry.size, flight.from.size, card.members.len())
                else {
                    continue;
                };
                let content = card_content_rect(
                    Rectangle::from_size(card.geometry.size),
                    flight.from.size,
                );
                let scale = (geometry.size.w / content.size.w).clamp(0.01, 100.);
                let settle = ((linear_t - (WORKSPACE_PLATE_SETTLE_END - WORKSPACE_PLATE_SETTLE))
                    / WORKSPACE_PLATE_SETTLE)
                    .clamp(0., 1.);
                let settle = settle * settle * (3. - 2. * settle);
                let trail = (std::f64::consts::PI
                    * (linear_t / WORKSPACE_PLATE_SETTLE_END).clamp(0., 1.))
                    .sin()
                    * (1. - settle);
                let alpha =
                    (WORKSPACE_PLATE_ALPHA + (1. - WORKSPACE_PLATE_ALPHA) * settle) as f32;
                let cos = angle.cos();
                let sin = angle.sin();
                for index in 1..layout.count {
                    let local = layout.card_rect(index);
                    let dx = ((local.loc.x - content.loc.x) * settle
                        + WORKSPACE_PLATE_TRAIL * layout.card.w * trail)
                        * scale;
                    let dy = ((local.loc.y - content.loc.y) * settle
                        + WORKSPACE_PLATE_TRAIL * layout.card.h * 0.22 * trail)
                        * scale;
                    let lift = 1. + trail * 0.08;
                    cards.push(StageRailCard {
                        core_id: flight.core_id | WORKSPACE_PLATE_KEY | ((index as u64) << 56),
                        workspace: None,
                        members: Vec::new(),
                        front: None,
                        privacy: CardPrivacy::Normal,
                        texture_size: layout.card,
                        geometry: Rectangle::new(
                            Point::from((
                                geometry.loc.x + dx * cos,
                                geometry.loc.y + dy + dx * sin * self.tuning.shear,
                            )),
                            Size::from((
                                layout.card.w * scale * lift,
                                layout.card.h * scale * lift,
                            )),
                        ),
                        angle,
                        alpha,
                        drop_target: false,
                        interactive: false,
                        plate: true,
                        texture_radius: self.tuning.radius,
                    });
                }
            }
        } else {
            icon_cards = cards
                .iter()
                .filter_map(|card| {
                    card.workspace.map(|_| StageRailIconCard {
                        members: card.members.clone(),
                        geometry: card.geometry,
                        angle: card.angle,
                        alpha: card.alpha,
                    })
                })
                .collect();
        }
        // The scene pass is front-to-back. Flight cards must stay above the
        // rail cards they are landing on, so they sort first; within each
        // group the established vertical order is unchanged. This runs after
        // the flight cards are appended above.
        cards.sort_by(|a, b| {
            let rank = |card: &StageRailCard| {
                if card.workspace.is_some() {
                    2
                } else if card.plate {
                    1
                } else {
                    0
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.geometry.loc.y.total_cmp(&b.geometry.loc.y))
        });
        // Part textures have a two-frame working set, retired after rendering.
        // Stable mesh IDs persist through hiding and across output plans.
        state.cards = cards.clone();
        if state
            .hover
            .is_some_and(|hover| !cards.iter().any(|card| card.core_id == hover))
        {
            state.hover = None;
        }

        // Textures are refreshed at a low cadence while the rail rests; all
        // animations reuse the existing textures.
        StageRailPlan {
            alpha: if state.workspace_swap.is_some() {
                1.
            } else {
                (state.reveal * 2.2).clamp(0., 1.) as f32
            },
            cards,
            icon_cards,
            refresh_textures: state.scroll_anim.is_none()
                && state.reveal_anim.is_none()
                && state.workspace_swap.is_none()
                && state.hover_flips.is_empty()
                && state.hover_lifts.is_empty()
                && state.card_entries.is_empty(),
        }
    }

    pub fn are_animations_ongoing_on(&self, output: &Output) -> bool {
        let outputs = self.outputs.borrow();
        let Some(state) = outputs.get(output) else {
            return false;
        };
        state
            .reveal_anim
            .as_ref()
            .is_some_and(|anim| !anim.is_done())
            || state.hover_flips.values().any(|anim| !anim.is_done())
            || state.hover_lifts.values().any(|anim| !anim.is_done())
            || state
                .workspace_swap
                .as_ref()
                .is_some_and(|anim| !anim.is_done())
            || state.card_entries.values().any(|anim| !anim.is_done())
            || state
                .scroll_anim
                .as_ref()
                .is_some_and(|anim| !anim.is_done())
    }

    pub fn advance_animations(&mut self) {
        let mut outputs = self.outputs.borrow_mut();
        for state in outputs.values_mut() {
            state.reveal_anim.take_if(|anim| anim.is_done());
            state.hover_flips.retain(|_, anim| !anim.is_done());
            state.hover_lifts.retain(|_, anim| !anim.is_done());
            if state
                .workspace_swap
                .as_ref()
                .is_some_and(|anim| anim.is_done())
            {
                state.workspace_swap = None;
                state.workspace_flights.clear();
                state.workspace_swap_source = None;
                state.workspace_swap_origin = None;
                state.reflow_cards.clear();
            }
            if state
                .scroll_anim
                .as_ref()
                .is_some_and(|anim| anim.is_done())
            {
                state.scroll = state.scroll_target;
                state.scroll_anim = None;
            }
        }
    }
}
