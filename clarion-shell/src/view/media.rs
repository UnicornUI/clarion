//! Bar media chip and its now-playing card.
use super::*;
use crate::services::system::{MediaControl, MediaSnapshot, SystemCommand};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::rc::Rc;

const WAVE_BARS: usize = 9;
const WAVE_REST: [f32; WAVE_BARS] = [0.42, 0.68, 0.55, 0.82, 0.62, 0.76, 0.48, 0.60, 0.38];
/// One equalizer bar as a monochrome SVG with a 1:8 aspect ratio. Timed
/// transformations animate these sprites in the scene itself, so playing media
/// stays smooth without re-rendering the bar every frame.
const WAVE_BAR_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="24" viewBox="0 0 3 24"><rect width="3" height="24" rx="1.5"/></svg>"#;

fn label(text: String, size: f32, weight: FontWeight, color: Hsla, cx: &App) -> AnyElement {
    div()
        .text_size(px(size))
        .line_height(px(size + 3.))
        .text_color(color)
        .child(menu_text(text, weight, color, cx))
        .into_any_element()
}

fn clock_text(seconds: f64) -> String {
    let seconds = seconds.max(0.).round() as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// Heights of the schematic equalizer bars. Paused and reduced-motion frames
/// keep a recognisable resting shape; playing frames advance a smooth phase.
fn wave_heights_for(bars: usize, phase: f32, playing: bool, reduced: bool) -> Vec<f32> {
    if !playing || reduced {
        return (0..bars).map(|index| WAVE_REST[index % WAVE_BARS]).collect();
    }
    (0..bars)
        .map(|index| {
            let primary = (phase * 4.6 + index as f32 * 0.83).sin().abs();
            let secondary = (phase * 2.3 + index as f32 * 1.41).sin().abs();
            (0.22 + primary * 0.46 + secondary * 0.24).clamp(0.12, 1.)
        })
        .collect()
}

/// Configuration shared by the parent view and a waveform child entity.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WaveConfig {
    playing: bool,
    reduced: bool,
    height: f32,
    bars: usize,
    color: Hsla,
    dim: Hsla,
}

impl Default for WaveConfig {
    fn default() -> Self {
        Self {
            playing: false,
            reduced: false,
            height: 24.,
            bars: WAVE_BARS,
            color: Hsla::default(),
            dim: Hsla::default(),
        }
    }
}

/// A tiny child view that owns the media waveform animation. Only this view
/// rebuilds at the waveform cadence; the parent Bar/Panel keeps its cached
/// frame while the bars move.
pub(super) struct WaveView {
    id: &'static str,
    config: Rc<RefCell<WaveConfig>>,
}

impl WaveView {
    fn render_wave(&self) -> AnyElement {
        let config = *self.config.borrow();
        let animated = config.playing && !config.reduced && !cfg!(test);
        let bar_width = (config.height / 8.).max(2.);
        let mut wave = div()
            .debug_selector(move || self.id.into())
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .h(px(config.height));
        let rest = wave_heights_for(config.bars, 0., false, config.reduced);
        for (index, value) in rest.into_iter().enumerate() {
            let color = if index % 2 == 0 {
                config.color
            } else {
                config.dim
            };
            if animated {
                // Each bar breathes between its own low and high height on its
                // own period, driven by the scene's synced clock.
                let seed = index * 37 + 11;
                let low = 0.24 + (seed % 20) as f32 / 100.;
                let high = 0.78 + ((seed * 7) % 22) as f32 / 100.;
                let period = std::time::Duration::from_millis(640 + (index * 137 % 560) as u64);
                let transformation = TimedTransformation::new(period)
                    .from(Transformation::scale(size(1., low)))
                    .to(Transformation::scale(size(1., high)))
                    .with_scale_easing(Easing::EaseInOut)
                    .alternate()
                    .with_max_fps(60.);
                wave = wave.child(
                    svg()
                        .data(WAVE_BAR_SVG)
                        .w(px(bar_width))
                        .h(px(config.height))
                        .text_color(color)
                        .with_timed_transformation(transformation),
                );
            } else {
                let bar_height = (2. + (config.height - 2.) * value).max(2.);
                wave = wave.child(
                    div()
                        .w(px(bar_width))
                        .h(px(bar_height))
                        .rounded_full()
                        .bg(color),
                );
            }
        }
        wave.into_any_element()
    }
}

impl Render for WaveView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.render_wave()
    }
}

/// Parent-side handle to one waveform child and its shared config.
pub(super) struct WaveHandle {
    entity: Entity<WaveView>,
    config: Rc<RefCell<WaveConfig>>,
}

impl WaveHandle {
    pub(super) fn new(
        id: &'static str,
        height: f32,
        bars: usize,
        cx: &mut Context<ShellView>,
    ) -> Self {
        let config = Rc::new(RefCell::new(WaveConfig {
            height,
            bars,
            ..Default::default()
        }));
        let child_config = config.clone();
        let entity = cx.new(|_| WaveView {
            id,
            config: child_config,
        });
        Self { entity, config }
    }

    fn configure(&self, playing: bool, reduced: bool, color: Hsla, dim: Hsla) -> bool {
        let mut config = self.config.borrow_mut();
        let next = WaveConfig {
            playing,
            reduced,
            color,
            dim,
            ..*config
        };
        if *config == next {
            return false;
        }
        *config = next;
        true
    }
}

impl ShellView {
    /// Keeps the waveform child entities in step with media playback and the
    /// current palette. The child notifies only itself, so a playing waveform
    /// does not rebuild the entire bar or panel view at its cadence.
    pub(super) fn sync_media_wave_views(
        &self,
        host: &ViewState,
        p: Palette,
        cx: &mut Context<Self>,
    ) {
        let playing = host
            .system
            .media
            .as_ref()
            .is_some_and(|media| media.playing);
        let reduced = host.prefs.reduce_motion;
        let dim = p.accent.opacity(0.58);
        for handle in [&self.bar_wave, &self.card_wave] {
            if handle.configure(playing, reduced, p.accent, dim) {
                let entity = handle.entity.clone();
                cx.defer(move |cx| {
                    let _ = entity.update(cx, |_, cx| cx.notify());
                });
            }
        }
    }

    fn media_art(image: Option<Arc<Image>>, size: f32, p: Palette, cx: &App) -> AnyElement {
        let mut circle = div()
            .debug_selector(|| "media-chip-art".into())
            .relative()
            .size(px(size))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(if image.is_some() {
                p.card
            } else {
                p.accent.opacity(0.22)
            });
        circle = match image {
            Some(image) => circle.child(img(image).size_full().rounded_full().object_fit(ObjectFit::Cover)),
            None => circle.child(
                div()
                    .text_size(px((size * 0.52).round()))
                    .line_height(px(size))
                    .text_color(p.accent)
                    .child(menu_text("♪".into(), FontWeight::NORMAL, p.accent, cx)),
            ),
        };
        circle.into_any_element()
    }

    fn cached_media_art(&self, media: &MediaSnapshot) -> Option<Arc<Image>> {
        let bytes = media.art_png.as_ref()?;
        let hash: [u8; 32] = Sha256::digest(bytes).into();
        self.image_cache
            .get(&format!("media-art:{}", icon_key(&hash)))
            .cloned()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bar_media_chip(
        &self,
        media: &MediaSnapshot,
        p: Palette,
        width: f32,
        scale: f32,
        bar_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let art_size = (22. * scale).round().clamp(16., 26.);
        // The album circle shares its centre with the capsule's rounded end,
        // so the inset matches the vertical gap on both sides.
        let inset = ((bar_height - art_size) / 2.).max(2.);
        let gap = (10. * scale).round().clamp(7., 12.);
        let text_max = (width * 0.11).round().clamp(64., 128.);
        let art = self.cached_media_art(media);
        let mut info = div().flex().flex_col().min_w_0().gap(px(0.));
        info = info.child(
            div()
                .max_w(px(text_max))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label(
                    media.title.clone(),
                    (13. * scale).clamp(11.5, 15.),
                    FontWeight::SEMIBOLD,
                    p.fg,
                    cx,
                )),
        );
        if !media.artist.is_empty() {
            info = info.child(
                div()
                    .max_w(px(text_max))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label(
                        media.artist.clone(),
                        (10.5 * scale).clamp(9.5, 12.),
                        FontWeight::NORMAL,
                        p.muted,
                        cx,
                    )),
            );
        }
        let anchor = BarAnchor::new();
        let anchor_click = anchor.clone();
        let h = self.host.clone();
        let output = self.output.clone();
        let art = Self::media_art(art, art_size, p, cx);
        let button = (20. * scale).round().clamp(16., 24.);
        let primary_button = (24. * scale).round().clamp(19., 28.);
        let button_gap = (4. * scale).round().clamp(2., 6.);
        // Both the resting waveform and the hover transport controls occupy the
        // same trailing slot, so hovering never shifts the chip or its popup
        // anchor.
        let trailing_width = button * 2. + primary_button + button_gap * 2.;
        let trailing = if self.media_chip_hover {
            div()
                .w_full()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(button_gap))
                .child(self.media_transport_button(
                    "media-chip-prev",
                    "media-skip-backward-symbolic",
                    "⏮",
                    MediaControl::Previous,
                    false,
                    button,
                    p,
                ))
                .child(self.media_transport_button(
                    "media-chip-play",
                    if media.playing {
                        "media-playback-pause-symbolic"
                    } else {
                        "media-playback-start-symbolic"
                    },
                    if media.playing { "⏸" } else { "▶" },
                    MediaControl::PlayPause,
                    true,
                    primary_button,
                    p,
                ))
                .child(self.media_transport_button(
                    "media-chip-next",
                    "media-skip-forward-symbolic",
                    "⏭",
                    MediaControl::Next,
                    false,
                    button,
                    p,
                ))
                .into_any_element()
        } else {
            self.bar_wave.entity.clone().into_any_element()
        };
        let trailing = div()
            .flex()
            .flex_none()
            .w(px(trailing_width))
            .h_full()
            .items_center()
            .justify_center()
            .child(trailing);
        div()
            .id("menu-media")
            .debug_selector(|| "menu-media".into())
            .relative()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(gap))
            .pl(px(inset))
            .pr(px(inset))
            .mr(px(1.))
            .rounded_full()
            .bg(p.fg.opacity(0.08))
            .hover(move |style| style.bg(p.fg.opacity(0.16)))
            .cursor_pointer()
            .child(anchor.measure())
            .child(art)
            .child(info)
            .child(trailing)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if this.media_chip_hover != *hovered {
                    this.media_chip_hover = *hovered;
                    cx.notify();
                }
            }))
            .on_click(move |event: &ClickEvent, _, cx| {
                let x = anchor_click.center(f32::from(event.position().x));
                h.update(cx, |host, cx| {
                    host.handle(
                        Action::on_output(
                            output.clone(),
                            Action::AnchoredPanel(Panel::Media, x),
                        ),
                        cx,
                    )
                });
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn media_transport_button(
        &self,
        id: &'static str,
        symbol: &str,
        fallback: &'static str,
        control: MediaControl,
        primary: bool,
        size: f32,
        p: Palette,
    ) -> AnyElement {
        let host = self.host.clone();
        let path = crate::icons::resolve(symbol);
        let glyph_size = (size * 0.5).round().clamp(12., 20.);
        let glyph = match path {
            Some(path) => self.glyph(&path, glyph_size, p),
            None => div()
                .text_size(px((glyph_size - 2.).max(10.)))
                .line_height(px(glyph_size))
                .text_color(p.fg)
                .child(fallback)
                .into_any_element(),
        };
        let mut button = div()
            .id(SharedString::from(id))
            .debug_selector(move || id.into())
            .size(px(size))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |style| style.bg(p.line))
            .child(glyph)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                host.update(cx, |host, cx| {
                    host.handle(
                        Action::Service(services::Command::System(SystemCommand::Media(
                            control,
                        ))),
                        cx,
                    )
                });
            });
        if primary {
            button = button.bg(p.accent.opacity(0.20));
        }
        button.into_any_element()
    }

    pub(super) fn media_panel(&self, host: &ViewState, p: Palette, cx: &App) -> AnyElement {
        let media = host.system.media.as_ref();
        let playing = media.is_some_and(|media| media.playing);
        let mut card = div()
            .debug_selector(|| "media-card".into())
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(11.));
        let Some(media) = media else {
            return card
                .items_center()
                .justify_center()
                .child(label(
                    "未在播放".into(),
                    15.,
                    FontWeight::SEMIBOLD,
                    p.fg,
                    cx,
                ))
                .into_any_element();
        };
        let art = self.cached_media_art(media);
        let art_element = match art {
            Some(image) => div()
                .debug_selector(|| "media-card-art".into())
                .size(px(92.))
                .flex_none()
                .rounded(px(20.))
                .overflow_hidden()
                .bg(rgba(0xffffff12))
                .child(img(image).size_full().rounded(px(20.)).object_fit(ObjectFit::Cover))
                .into_any_element(),
            None => div()
                .debug_selector(|| "media-card-art".into())
                .size(px(92.))
                .flex_none()
                .rounded(px(20.))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .bg(p.accent.opacity(0.20))
                .child(
                    div()
                        .text_size(px(34.))
                        .line_height(px(92.))
                        .text_color(p.accent)
                        .child(menu_text("♪".into(), FontWeight::NORMAL, p.accent, cx)),
                )
                .into_any_element(),
        };
        let info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .debug_selector(|| "media-card-title".into())
                    .w_full()
                    .text_center()
                    .text_size(px(17.))
                    .line_height(px(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.fg)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(menu_text(media.title.clone(), FontWeight::SEMIBOLD, p.fg, cx)),
            )
            .child(
                div()
                    .debug_selector(|| "media-card-artist".into())
                    .w_full()
                    .text_center()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(p.muted)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(menu_text(
                        if media.artist.is_empty() {
                            "未知艺术家".into()
                        } else {
                            media.artist.clone()
                        },
                        FontWeight::NORMAL,
                        p.muted,
                        cx,
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "media-card-transport".into())
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(14.))
                    .mt(px(2.))
                    .child(self.media_transport_button(
                        "media-card-prev",
                        "media-skip-backward-symbolic",
                        "⏮",
                        MediaControl::Previous,
                        false,
                        34.,
                        p,
                    ))
                    .child(self.media_transport_button(
                        "media-card-play",
                        if playing {
                            "media-playback-pause-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        },
                        if playing { "⏸" } else { "▶" },
                        MediaControl::PlayPause,
                        true,
                        42.,
                        p,
                    ))
                    .child(self.media_transport_button(
                        "media-card-next",
                        "media-skip-forward-symbolic",
                        "⏭",
                        MediaControl::Next,
                        false,
                        34.,
                        p,
                    )),
            );
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(art_element)
                .child(info),
        );
        let (position, length) = (
            media.position.unwrap_or(0.).max(0.),
            media.length.unwrap_or(0.).max(0.),
        );
        let fraction = if length > 0. {
            (position / length).clamp(0., 1.)
        } else {
            0.
        };
        card = card.child(
            div()
                .debug_selector(|| "media-card-progress".into())
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.line.opacity(0.7))
                        .child(
                            div()
                                .h_full()
                                .w(relative(fraction as f32))
                                .rounded_full()
                                .bg(p.accent),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(label(
                            clock_text(position),
                            10.,
                            FontWeight::NORMAL,
                            p.muted,
                            cx,
                        ))
                        .child(label(
                            if length > 0. {
                                clock_text(length)
                            } else {
                                "--:--".into()
                            },
                            10.,
                            FontWeight::NORMAL,
                            p.muted,
                            cx,
                        )),
                ),
        );
        card = card
            .child(div().flex_1())
            .child(div().w_full().child(self.card_wave.entity.clone()));
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use ::core::prelude::v1::test;

    use super::*;

    #[test]
    fn paused_and_reduced_motion_waveforms_rest_while_playing_moves() {
        assert_eq!(wave_heights_for(WAVE_BARS, 0.4, false, false), WAVE_REST.to_vec());
        assert_eq!(wave_heights_for(WAVE_BARS, 0.4, true, true), WAVE_REST.to_vec());
        let a = wave_heights_for(WAVE_BARS, 0.4, true, false);
        let b = wave_heights_for(WAVE_BARS, 0.7, true, false);
        assert_eq!(a.len(), WAVE_BARS);
        assert_ne!(a, b);
        assert!(a.iter().chain(b.iter()).all(|value| (0.12..=1.0).contains(value)));
    }
}
