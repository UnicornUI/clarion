//! Bar media chip and its now-playing card.
use super::*;
use crate::services::system::{MediaControl, MediaSnapshot, SystemCommand};
use sha2::{Digest, Sha256};

const WAVE_BARS: usize = 9;
const WAVE_TICK: std::time::Duration = std::time::Duration::new(0, 140_000_000);
const WAVE_REST: [f32; WAVE_BARS] = [0.42, 0.68, 0.55, 0.82, 0.62, 0.76, 0.48, 0.60, 0.38];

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
pub(super) fn wave_heights(phase: f32, playing: bool, reduced: bool) -> Vec<f32> {
    if !playing || reduced {
        return WAVE_REST.to_vec();
    }
    (0..WAVE_BARS)
        .map(|index| {
            let primary = (phase * 4.6 + index as f32 * 0.83).sin().abs();
            let secondary = (phase * 2.3 + index as f32 * 1.41).sin().abs();
            (0.22 + primary * 0.46 + secondary * 0.24).clamp(0.12, 1.)
        })
        .collect()
}

fn media_waveform(
    id: &'static str,
    height: f32,
    bar_width: f32,
    gap: f32,
    phase: f32,
    playing: bool,
    reduced: bool,
    p: Palette,
) -> AnyElement {
    let mut wave = div()
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap(px(gap))
        .h(px(height));
    for (index, value) in wave_heights(phase, playing, reduced).into_iter().enumerate() {
        let bar_height = (2. + (height - 2.) * value).max(2.);
        let color = if index % 2 == 0 {
            p.accent
        } else {
            p.accent.opacity(0.58)
        };
        wave = wave.child(
            div()
                .w(px(bar_width))
                .h(px(bar_height))
                .rounded_full()
                .bg(color),
        );
    }
    wave.into_any_element()
}

impl ShellView {
    /// Runs a low-cadence repaint clock only while a media waveform is visible
    /// and actually playing. Dropping the task on pause/reduced-motion parks it.
    pub(super) fn ensure_media_wave_animation(
        &mut self,
        host: &ViewState,
        cx: &mut Context<Self>,
    ) {
        let relevant = matches!(self.kind, Surface::Bar)
            || (matches!(self.kind, Surface::Panel) && matches!(host.panel, Some(Panel::Media)));
        let active = relevant
            && host
                .system
                .media
                .as_ref()
                .is_some_and(|media| media.playing)
            && !host.prefs.reduce_motion;
        if !active {
            self.media_wave_ticker = None;
            return;
        }
        if self.media_wave_ticker.is_some() {
            return;
        }
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| loop {
            executor.timer(WAVE_TICK).await;
            let keep = this
                .update(cx, |view, cx| {
                    let relevant = matches!(view.kind, Surface::Bar)
                        || (matches!(view.kind, Surface::Panel)
                            && matches!(view.state.panel, Some(Panel::Media)));
                    let playing = relevant
                        && view
                            .state
                            .system
                            .media
                            .as_ref()
                            .is_some_and(|media| media.playing)
                        && !view.state.prefs.reduce_motion;
                    if playing {
                        cx.notify();
                    }
                    playing
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        });
        self.media_wave_ticker = Some(task);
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

    pub(super) fn bar_media_chip(
        &self,
        media: &MediaSnapshot,
        p: Palette,
        width: f32,
        scale: f32,
        cx: &App,
    ) -> AnyElement {
        let playing = media.playing;
        let reduced = self.state.prefs.reduce_motion;
        let phase = self.popup_epoch.elapsed().as_secs_f32();
        let art_size = (27. * scale).round().clamp(22., 32.);
        let title_max = (width * 0.18).clamp(96., 220.);
        let art = self.cached_media_art(media);
        let mut info = div().flex().flex_col().min_w_0().gap(px(0.));
        info = info.child(
            div()
                .max_w(px(title_max))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label(
                    media.title.clone(),
                    (12.5 * scale).clamp(11., 14.),
                    FontWeight::SEMIBOLD,
                    p.fg,
                    cx,
                )),
        );
        if width > 860. && !media.artist.is_empty() {
            info = info.child(
                div()
                    .max_w(px(title_max))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label(
                        media.artist.clone(),
                        (9.5 * scale).clamp(9., 11.),
                        FontWeight::NORMAL,
                        p.muted,
                        cx,
                    )),
            );
        }
        let h = self.host.clone();
        let output = self.output.clone();
        let art = Self::media_art(art, art_size, p, cx);
        let wave = media_waveform(
            "media-chip-waveform",
            (16. * scale).clamp(12., 20.),
            2.5,
            2.,
            phase,
            playing,
            reduced,
            p,
        );
        div()
            .id("menu-media")
            .debug_selector(|| "menu-media".into())
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px((9. * scale).round()))
            .px(px((9. * scale).round()))
            .mr(px(2.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(move |style| style.bg(p.line))
            .child(art)
            .child(info)
            .child(wave)
            .on_click(move |event: &ClickEvent, _, cx| {
                let x = f32::from(event.position().x);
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

    fn media_transport_button(
        &self,
        id: &'static str,
        symbol: &str,
        fallback: &'static str,
        control: MediaControl,
        primary: bool,
        p: Palette,
    ) -> AnyElement {
        let host = self.host.clone();
        let path = crate::icons::resolve(symbol);
        let glyph = match path {
            Some(path) => self.glyph(&path, 18., p),
            None => div()
                .text_size(px(16.))
                .line_height(px(18.))
                .text_color(p.fg)
                .child(fallback)
                .into_any_element(),
        };
        let mut button = div()
            .id(SharedString::from(id))
            .debug_selector(move || id.into())
            .size(px(if primary { 42. } else { 34. }))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |style| style.bg(p.line))
            .child(glyph)
            .on_click(move |_, _, cx| {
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
        let reduced = host.prefs.reduce_motion;
        let phase = self.popup_epoch.elapsed().as_secs_f32();
        let mut card = macos_controls::control_card(p)
            .debug_selector(|| "media-card".into())
            .w_full()
            .h_full()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.));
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
        let status = if playing { "正在播放" } else { "已暂停" };
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(if playing { p.accent } else { p.muted }),
                )
                .child(label(
                    status.into(),
                    11.,
                    FontWeight::MEDIUM,
                    p.muted,
                    cx,
                )),
        );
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
            );
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(art_element)
                .child(info),
        );
        card = card.child(
            div().px(px(2.)).child(media_waveform(
                "media-card-waveform",
                36.,
                4.,
                3.,
                phase,
                playing,
                reduced,
                p,
            )),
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
        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .child(self.media_transport_button(
                    "media-card-prev",
                    "media-skip-backward-symbolic",
                    "⏮",
                    MediaControl::Previous,
                    false,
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
                    p,
                ))
                .child(self.media_transport_button(
                    "media-card-next",
                    "media-skip-forward-symbolic",
                    "⏭",
                    MediaControl::Next,
                    false,
                    p,
                )),
        );
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use ::core::prelude::v1::test;

    use super::*;

    #[test]
    fn paused_and_reduced_motion_waveforms_rest_while_playing_moves() {
        assert_eq!(wave_heights(0.4, false, false), WAVE_REST.to_vec());
        assert_eq!(wave_heights(0.4, true, true), WAVE_REST.to_vec());
        let a = wave_heights(0.4, true, false);
        let b = wave_heights(0.7, true, false);
        assert_eq!(a.len(), WAVE_BARS);
        assert_ne!(a, b);
        assert!(a.iter().chain(b.iter()).all(|value| (0.12..=1.0).contains(value)));
    }
}
