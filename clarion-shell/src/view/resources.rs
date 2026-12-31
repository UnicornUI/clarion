//! Bar resource chip (CPU / memory / GPU) and its detail card, following the
//! Mandara resources dashboard's sections adapted to Clarion's surface style.
use super::*;
use crate::services::system::{DiskReading, GpuReading, ResourcesState, TopAppReading};

const CHIP_RING_STROKE: f32 = 3.4;
const TILE_H: f32 = 138.;
const TILE_RADIUS: f32 = 18.;
const CARD_PAD: f32 = 16.;

fn text(value: String, size: f32, weight: FontWeight, color: Hsla, cx: &App) -> AnyElement {
    div()
        .text_size(px(size))
        .line_height(px(size + 3.))
        .text_color(color)
        .child(menu_text(value, weight, color, cx))
        .into_any_element()
}

fn ring_meter(value: Option<f32>, color: Hsla, track: Hsla, size: f32, stroke: f32) -> AnyElement {
    let fraction = value.unwrap_or(0.).clamp(0., 1.);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                let center = bounds.center();
                let radius =
                    f32::from(bounds.size.width.min(bounds.size.height)) / 2. - stroke / 2.;
                let paint_arc =
                    |start: f32, sweep: f32, width: f32, color: Hsla, window: &mut Window| {
                        if sweep.abs() < 0.0001 {
                            return;
                        }
                        let steps = ((sweep.abs() / std::f32::consts::TAU) * 48.).ceil().max(2.);
                        let mut path = PathBuilder::stroke(px(width));
                        for index in 0..=steps as usize {
                            let angle = start + sweep * index as f32 / steps;
                            let point = point(
                                center.x + px(radius * angle.cos()),
                                center.y + px(radius * angle.sin()),
                            );
                            if index == 0 {
                                path.move_to(point);
                            } else {
                                path.line_to(point);
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    };
                paint_arc(
                    -std::f32::consts::FRAC_PI_2,
                    std::f32::consts::TAU,
                    stroke,
                    track,
                    window,
                );
                if fraction > 0.002 {
                    paint_arc(
                        -std::f32::consts::FRAC_PI_2,
                        std::f32::consts::TAU * fraction,
                        stroke,
                        color,
                        window,
                    );
                }
            },
            )
            .size(px(size)),
        )
        .into_any_element()
}

fn sparkline(history: &[f32], color: Hsla, height: f32) -> AnyElement {
    let values: Vec<f32> = history.iter().copied().map(|value| value.clamp(0., 1.)).collect();
    div()
        .w_full()
        .h(px(height))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                if width <= 0. || height <= 0. {
                    return;
                }
                let y = |value: f32| bounds.top() + px(height - 2. - (height - 4.) * value);
                let points: Vec<Point<Pixels>> = if values.is_empty() {
                    vec![
                        point(bounds.left() + px(1.), y(0.)),
                        point(bounds.right() - px(1.), y(0.)),
                    ]
                } else if values.len() == 1 {
                    vec![
                        point(bounds.left() + px(1.), y(values[0])),
                        point(bounds.right() - px(1.), y(values[0])),
                    ]
                } else {
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| {
                            let x = bounds.left()
                                + px(width * index as f32 / (values.len() - 1).max(1) as f32);
                            point(x, y(*value))
                        })
                        .collect()
                };
                let mut fill = PathBuilder::fill();
                fill.move_to(point(points[0].x, bounds.bottom() - px(1.)));
                for point in &points {
                    fill.line_to(*point);
                }
                fill.line_to(point(points[points.len() - 1].x, bounds.bottom() - px(1.)));
                fill.close();
                if let Ok(path) = fill.build() {
                    window.paint_path(path, color.opacity(0.14));
                }
                let mut line = PathBuilder::stroke(px(1.6));
                for (index, point) in points.iter().enumerate() {
                    if index == 0 {
                        line.move_to(*point);
                    } else {
                        line.line_to(*point);
                    }
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, color);
                }
            },
            )
            .w_full()
            .h(px(height)),
        )
        .into_any_element()
}

fn meter(fraction: f32, height: f32, color: Hsla, track: Hsla) -> AnyElement {
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(track)
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0., 1.)))
                .rounded_full()
                .bg(color),
        )
        .into_any_element()
}

fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024. * 1024. * 1024.;
    const MIB: f64 = 1024. * 1024.;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.1} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.0} MB", value / MIB)
    } else if bytes >= 1024 {
        format!("{:.0} KB", value / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days} 天 {hours} 小时")
    } else if hours > 0 {
        format!("{hours} 小时 {minutes} 分")
    } else {
        format!("{minutes} 分钟")
    }
}

fn percent_number(value: Option<f32>) -> String {
    value
        .map(|value| format!("{}", (value.clamp(0., 1.) * 100.).round() as i32))
        .unwrap_or_else(|| "—".into())
}

fn hot_color(value: Option<f32>, threshold: f32, normal: Hsla) -> Hsla {
    if value.is_some_and(|value| value >= threshold) {
        rgb(0xff9f0a).into()
    } else {
        normal
    }
}

pub(super) fn memory_color() -> Hsla {
    rgb(0x30d158).into()
}
pub(super) fn gpu_color() -> Hsla {
    rgb(0xff9f0a).into()
}

fn heat_color(celsius: f32, warm: f32, hot: f32) -> Hsla {
    if celsius >= hot {
        rgb(0xff453a).into()
    } else if celsius >= warm {
        rgb(0xff9f0a).into()
    } else {
        rgb(0x30d158).into()
    }
}

fn disk_label(mount: &str) -> String {
    match mount {
        "/" => "系统".into(),
        "/home" => "主目录".into(),
        other => other
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(other)
            .to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn chip_metric(
    id: &'static str,
    ring_id: &'static str,
    name: &'static str,
    value: Option<f32>,
    color: Hsla,
    hot: f32,
    ring_size: f32,
    p: Palette,
    cx: &App,
) -> AnyElement {
    let ink = hot_color(value, hot, p.fg);
    div()
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap(px(7.))
        .child(
            div()
                .debug_selector(move || ring_id.into())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(ring_size))
                .child(ring_meter(
                    value,
                    color,
                    p.fg.opacity(0.24),
                    ring_size,
                    CHIP_RING_STROKE,
                )),
        )
        .child(
            div()
                .w(px(44.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(0.))
                .child(text(name.into(), 11., FontWeight::SEMIBOLD, p.muted, cx))
                .child(text(
                    value
                        .map(|value| format!("{}%", (value.clamp(0., 1.) * 100.).round() as i32))
                        .unwrap_or_else(|| "—".into()),
                    13.5,
                    FontWeight::SEMIBOLD,
                    ink,
                    cx,
                )),
        )
        .into_any_element()
}

fn section_label(label: &str, p: Palette, cx: &App) -> AnyElement {
    text(label.into(), 11., FontWeight::SEMIBOLD, p.muted, cx)
}

fn card(p: Palette) -> Div {
    div()
        .rounded(px(TILE_RADIUS))
        .border_1()
        .border_color(p.card_line)
        .bg(p.card)
}

impl ShellView {
    pub(super) fn bar_resources_chip(
        &self,
        host: &ViewState,
        p: Palette,
        scale: f32,
        ring_size: f32,
        cx: &App,
    ) -> AnyElement {
        let resources = &host.system.resources;
        let cpu = if resources.available {
            Some(resources.cpu)
        } else {
            None
        };
        let memory = if resources.available && resources.memory_total > 0 {
            Some(resources.memory_fraction())
        } else {
            None
        };
        let gpu = if resources.available {
            resources.gpu_fraction()
        } else {
            None
        };
        let h = self.host.clone();
        let output = self.output.clone();
        let anchor = BarAnchor::new();
        let anchor_click = anchor.clone();
        // The resource rings read larger than the bar glyphs they sit next to.
        let ring = (ring_size * 1.25).round().clamp(18., 30.);
        div()
            .id("menu-resources")
            .debug_selector(|| "menu-resources".into())
            .relative()
            .h_full()
            .flex()
            .items_center()
            .gap(px((12. * scale).round().clamp(10., 15.)))
            .px(px((9. * scale).round().clamp(7., 12.)))
            .mr(px(1.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(move |style| style.bg(p.line))
            .child(anchor.measure())
            .child(chip_metric(
                "resources-chip-cpu",
                "resources-chip-cpu-ring",
                "CPU",
                cpu,
                p.accent,
                0.85,
                ring,
                p,
                cx,
            ))
            .child(chip_metric(
                "resources-chip-mem",
                "resources-chip-mem-ring",
                "MEM",
                memory,
                memory_color(),
                0.90,
                ring,
                p,
                cx,
            ))
            .child(chip_metric(
                "resources-chip-gpu",
                "resources-chip-gpu-ring",
                "GPU",
                gpu,
                gpu_color(),
                0.90,
                ring,
                p,
                cx,
            ))
            .on_click(move |event: &ClickEvent, _, cx| {
                let x = anchor_click.center(f32::from(event.position().x));
                h.update(cx, |host, cx| {
                    host.handle(
                        Action::on_output(
                            output.clone(),
                            Action::AnchoredPanel(Panel::Resources, x),
                        ),
                        cx,
                    )
                });
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn metric_tile(
        id: &'static str,
        spark_id: &'static str,
        detail_id: Option<&'static str>,
        title: &str,
        corner: String,
        value: Option<f32>,
        detail: String,
        history: &[f32],
        color: Hsla,
        hot: f32,
        p: Palette,
        cx: &App,
    ) -> AnyElement {
        let ink = hot_color(value, hot, p.fg);
        let number = div()
            .flex()
            .items_end()
            .gap(px(2.))
            .child(text(
                percent_number(value),
                32.,
                FontWeight::MEDIUM,
                ink,
                cx,
            ));
        let number = if value.is_some() {
            number.child(
                div()
                    .pb(px(5.))
                    .child(text("%".into(), 14., FontWeight::MEDIUM, p.muted, cx)),
            )
        } else {
            number
        };
        let detail_row = div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(text(detail, 11., FontWeight::NORMAL, p.muted, cx));
        let detail_row = if let Some(detail_id) = detail_id {
            detail_row.debug_selector(move || detail_id.into()).into_any_element()
        } else {
            detail_row.into_any_element()
        };
        card(p)
            .debug_selector(move || id.into())
            .flex_1()
            .min_w_0()
            .h(px(TILE_H))
            .p(px(CARD_PAD))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .bg(color),
                    )
                    .child(text(
                        title.into(),
                        12.5,
                        FontWeight::MEDIUM,
                        p.muted,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(text(
                        corner,
                        10.5,
                        FontWeight::NORMAL,
                        p.muted,
                        cx,
                    )),
            )
            .child(div().mt(px(4.)).child(number))
            .child(div().mt(px(3.)).child(detail_row))
            .child(div().flex_1())
            .child(
                div()
                    .debug_selector(move || spark_id.into())
                    .w_full()
                    .h(px(36.))
                    .child(sparkline(history, color, 36.)),
            )
            .into_any_element()
    }

    fn gpu_card(
        gpu: Option<&GpuReading>,
        history: &[f32],
        fallback_name: &str,
        p: Palette,
        cx: &App,
    ) -> AnyElement {
        let Some(gpu) = gpu else {
            return card(p)
                .debug_selector(|| "resources-card-gpu".into())
                .w_full()
                .p(px(CARD_PAD))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(text(
                    "图形处理器".into(),
                    12.5,
                    FontWeight::SEMIBOLD,
                    p.muted,
                    cx,
                ))
                .child(text(
                    "未检测到 GPU 占用信息".into(),
                    12.,
                    FontWeight::NORMAL,
                    p.muted,
                    cx,
                ))
                .into_any_element();
        };
        let accent = gpu_color();
        let name = if gpu.name.is_empty() {
            if fallback_name.is_empty() {
                "GPU".into()
            } else {
                fallback_name.to_owned()
            }
        } else {
            gpu.name.clone()
        };
        let clock = gpu.clock_mhz.map(|mhz| {
            if mhz >= 1000 {
                format!("{:.2} GHz", mhz as f32 / 1000.)
            } else {
                format!("{mhz} MHz")
            }
        });
        let sub = match clock {
            Some(clock) => format!("显卡 · {clock}"),
            None => "显卡".into(),
        };
        let temp = gpu.temperature_c.map(|temp| {
            text(
                format!("{temp:.0}°C"),
                12.,
                FontWeight::SEMIBOLD,
                heat_color(temp, 80., 95.),
                cx,
            )
        });
        let load = div()
            .flex()
            .items_end()
            .gap(px(2.))
            .child(text(
                percent_number(gpu.utilization),
                27.,
                FontWeight::MEDIUM,
                p.fg,
                cx,
            ));
        let load = if gpu.utilization.is_some() {
            load.child(
                div()
                    .pb(px(5.))
                    .child(text("%".into(), 12., FontWeight::MEDIUM, p.muted, cx)),
            )
        } else {
            load
        };
        let mut card = card(p)
            .debug_selector(|| "resources-card-gpu".into())
            .w_full()
            .p(px(CARD_PAD))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .bg(accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(text(name, 13., FontWeight::SEMIBOLD, p.fg, cx)),
                    ),
            )
            .child(
                div()
                    .mt(px(3.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(text(sub, 10.5, FontWeight::NORMAL, p.muted, cx)),
                    )
                    .when_some(temp, |row, temp| row.child(temp)),
            )
            .child(
                div()
                    .mt(px(6.))
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(load)
                    .child(
                        div()
                            .debug_selector(|| "resources-card-gpu-sparkline".into())
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .child(sparkline(history, accent, 32.)),
                    ),
            );
        if let (Some(used), Some(total)) = (gpu.memory_used, gpu.memory_total) {
            let fraction = (used as f64 / total.max(1) as f64).clamp(0., 1.) as f32;
            card = card
                .child(
                    div()
                        .debug_selector(|| "resources-card-gpu-detail".into())
                        .mt(px(8.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(text(
                            "显存".into(),
                            10.5,
                            FontWeight::MEDIUM,
                            p.muted,
                            cx,
                        ))
                        .child(div().flex_1())
                        .child(text(
                            format!("{} / {}", format_bytes(used), format_bytes(total)),
                            10.5,
                            FontWeight::NORMAL,
                            p.muted,
                            cx,
                        )),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .child(meter(fraction, 5., accent, p.line.opacity(0.55))),
                );
        }
        card.into_any_element()
    }

    fn temp_cell(
        id: &'static str,
        label: &'static str,
        detail: &'static str,
        temp: Option<f32>,
        warm: f32,
        hot: f32,
        p: Palette,
        cx: &App,
    ) -> AnyElement {
        let color = temp.map(|value| heat_color(value, warm, hot)).unwrap_or(p.muted);
        let fraction = temp
            .map(|value| ((value - 20.) / (hot - 20.)).clamp(0., 1.))
            .unwrap_or(0.);
        card(p)
            .debug_selector(move || id.into())
            .flex_1()
            .min_w_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(text(label.into(), 12., FontWeight::MEDIUM, p.fg, cx))
                    .child(div().flex_1())
                    .child(text(
                        temp.map(|value| format!("{value:.0}°C"))
                            .unwrap_or_else(|| "—".into()),
                        12.5,
                        FontWeight::SEMIBOLD,
                        color,
                        cx,
                    )),
            )
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text(detail.into(), 10., FontWeight::NORMAL, p.muted, cx)),
            )
            .child(meter(fraction, 4., color, p.line.opacity(0.55)))
            .into_any_element()
    }

    fn storage_section(disks: &[DiskReading], p: Palette, cx: &App) -> AnyElement {
        let mut section = div()
            .debug_selector(|| "resources-card-storage".into())
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_label("存储", p, cx));
        if disks.is_empty() {
            return section
                .child(text("采样中…".into(), 11., FontWeight::NORMAL, p.muted, cx))
                .into_any_element();
        }
        for (index, disk) in disks.iter().enumerate() {
            let fraction = (disk.used as f64 / disk.total.max(1) as f64).clamp(0., 1.) as f32;
            let color = if fraction > 0.90 {
                rgb(0xff453a).into()
            } else if fraction > 0.80 {
                rgb(0xff9f0a).into()
            } else {
                memory_color()
            };
            let selector = format!("resources-disk-{index}");
            section = section.child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .h(px(20.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .size(px(7.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(color),
                            )
                            .child(text(
                                disk_label(&disk.mount),
                                12.,
                                FontWeight::MEDIUM,
                                p.fg,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(text(
                                        format!("{} · {}", disk.mount, disk.fstype),
                                        10.,
                                        FontWeight::NORMAL,
                                        p.muted,
                                        cx,
                                    )),
                            )
                            .child(text(
                                format!("{} / {}", format_bytes(disk.used), format_bytes(disk.total)),
                                10.,
                                FontWeight::NORMAL,
                                p.muted,
                                cx,
                            ))
                            .child(
                                div()
                                    .w(px(38.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .child(text(
                                        format!("{}%", (fraction * 100.).round() as i32),
                                        11.5,
                                        FontWeight::SEMIBOLD,
                                        color,
                                        cx,
                                    )),
                            ),
                    )
                    .child(meter(fraction, 5., color, p.line.opacity(0.55))),
            );
        }
        section.into_any_element()
    }

    fn top_apps_section(apps: &[TopAppReading], p: Palette, cx: &App) -> AnyElement {
        let mut section = div()
            .debug_selector(|| "resources-card-top-apps".into())
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(section_label("最耗资源的应用", p, cx));
        if apps.is_empty() {
            return section
                .child(text("测量中…".into(), 11., FontWeight::NORMAL, p.muted, cx))
                .into_any_element();
        }
        let max_cpu = apps
            .iter()
            .map(|app| app.cpu)
            .fold(0.0001_f32, f32::max);
        let palette_colors: [Hsla; 4] = [
            p.accent,
            memory_color(),
            gpu_color(),
            rgb(0xbf5af2).into(),
        ];
        for (index, app) in apps.iter().enumerate() {
            let tint = palette_colors[index % palette_colors.len()];
            let initial = app
                .name
                .chars()
                .next()
                .map(|character| character.to_uppercase().collect::<String>())
                .unwrap_or_else(|| "?".into());
            let selector = format!("resources-top-{index}");
            let mut row = div()
                .debug_selector(move || selector.clone())
                .h(px(30.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .rounded(px(6.))
                        .bg(tint.opacity(0.18))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(text(initial, 10., FontWeight::SEMIBOLD, tint, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(text(
                                    app.name.clone(),
                                    12.,
                                    FontWeight::NORMAL,
                                    p.fg,
                                    cx,
                                )),
                        ),
                );
            if app.count > 1 {
                row = row.child(
                    div()
                        .px(px(5.))
                        .rounded_full()
                        .bg(p.line.opacity(0.6))
                        .child(text(
                            format!("×{}", app.count),
                            9.5,
                            FontWeight::NORMAL,
                            p.muted,
                            cx,
                        )),
                );
            }
            row = row
                .child(
                    div()
                        .w(px(48.))
                        .flex_none()
                        .child(meter(
                            (app.cpu / max_cpu).clamp(0., 1.),
                            4.,
                            p.accent,
                            p.line.opacity(0.55),
                        )),
                )
                .child(
                    div()
                        .w(px(44.))
                        .flex_none()
                        .text_right()
                        .child(text(
                            format!("{:.1}%", app.cpu.clamp(0., 1.) * 100.),
                            11.5,
                            FontWeight::MEDIUM,
                            p.fg,
                            cx,
                        )),
                )
                .child(
                    div()
                        .w(px(58.))
                        .flex_none()
                        .text_right()
                        .child(text(
                            format_bytes(app.memory),
                            10.,
                            FontWeight::NORMAL,
                            p.muted,
                            cx,
                        )),
                );
            section = section.child(row);
        }
        section.into_any_element()
    }

    pub(super) fn resources_panel(&self, host: &ViewState, p: Palette, cx: &App) -> AnyElement {
        let resources: &ResourcesState = &host.system.resources;
        let available = resources.available;
        let cpu = available.then_some(resources.cpu);
        let memory = (available && resources.memory_total > 0).then(|| resources.memory_fraction());
        let gpu = if available {
            resources.gpu.as_ref()
        } else {
            None
        };
        let gpu_load = gpu.and_then(|gpu| gpu.utilization);
        let cpu_history = if resources.cpu_history.is_empty() {
            vec![resources.cpu]
        } else {
            resources.cpu_history.clone()
        };
        let memory_history = if resources.memory_history.is_empty() {
            vec![memory.unwrap_or(0.)]
        } else {
            resources.memory_history.clone()
        };
        let gpu_history = if resources.gpu_history.is_empty() {
            vec![gpu_load.unwrap_or(0.)]
        } else {
            resources.gpu_history.clone()
        };
        let load = if available {
            format!(
                "负载 {:.2} · {:.2} · {:.2}",
                resources.load[0], resources.load[1], resources.load[2]
            )
        } else {
            "采样中…".into()
        };
        let cpu_corner = match (resources.cpu_freq_ghz, resources.cpu_temp_c) {
            (Some(freq), Some(temp)) => format!("{freq:.1} GHz · {temp:.0}°C"),
            (Some(freq), None) => format!("{freq:.1} GHz"),
            (None, Some(temp)) => format!("{temp:.0}°C"),
            (None, None) => "—".into(),
        };
        let memory_detail = if resources.memory_total > 0 {
            format!(
                "{} / {}",
                format_bytes(resources.memory_used),
                format_bytes(resources.memory_total)
            )
        } else {
            "采样中…".into()
        };
        let memory_corner = if resources.swap_total > 0 {
            format!("Swap {}", format_bytes(resources.swap_used))
        } else {
            "Swap 未启用".into()
        };
        let uptime = if available {
            format!("已运行 {}", format_uptime(resources.uptime_secs))
        } else {
            "采样中…".into()
        };
        let host_line = {
            let hostname = host.system.facts.hostname.trim();
            let kernel = host.system.facts.kernel.trim();
            match (hostname.is_empty(), kernel.is_empty()) {
                (false, false) => format!("{hostname} · Linux {kernel}"),
                (false, true) => hostname.to_owned(),
                (true, false) => format!("Linux {kernel}"),
                (true, true) => "Clarion".into(),
            }
        };
        let accent = p.accent;
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(34.))
                    .flex_none()
                    .rounded(px(10.))
                    .bg(accent.opacity(0.18))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.symbol("performance", 18., p)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(text(
                        "系统".into(),
                        15.,
                        FontWeight::SEMIBOLD,
                        p.fg,
                        cx,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(text(
                                host_line,
                                10.5,
                                FontWeight::NORMAL,
                                p.muted,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "resources-card-uptime".into())
                    .px(px(10.))
                    .py(px(5.))
                    .rounded_full()
                    .border_1()
                    .border_color(p.card_line)
                    .bg(p.card)
                    .child(text(uptime, 10.5, FontWeight::NORMAL, p.muted, cx)),
            );
        let mut content = div()
            .debug_selector(|| "resources-card".into())
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(6.))
            .child(header)
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .gap(px(10.))
                    .child(Self::metric_tile(
                        "resources-card-cpu",
                        "resources-card-cpu-sparkline",
                        Some("resources-card-load"),
                        "CPU",
                        cpu_corner.clone(),
                        cpu,
                        load,
                        &cpu_history,
                        p.accent,
                        0.85,
                        p,
                        cx,
                    ))
                    .child(Self::metric_tile(
                        "resources-card-memory",
                        "resources-card-memory-sparkline",
                        None,
                        "内存",
                        memory_corner,
                        memory,
                        memory_detail,
                        &memory_history,
                        memory_color(),
                        0.90,
                        p,
                        cx,
                    )),
            )
            .child(section_label("图形处理器", p, cx))
            .child(Self::gpu_card(
                gpu,
                &gpu_history,
                &host.system.facts.gpu,
                p,
                cx,
            ));
        let cpu_temp = resources.cpu_temp_c;
        let gpu_temp = gpu.and_then(|gpu| gpu.temperature_c);
        if cpu_temp.is_some() || gpu_temp.is_some() {
            content = content
                .child(section_label("温度", p, cx))
                .child(
                    div()
                        .flex()
                        .items_stretch()
                        .gap(px(10.))
                        .child(Self::temp_cell(
                            "resources-card-temp-cpu",
                            "CPU",
                            "处理器温度",
                            cpu_temp,
                            75.,
                            90.,
                            p,
                            cx,
                        ))
                        .child(Self::temp_cell(
                            "resources-card-temp-gpu",
                            "GPU",
                            "显卡温度",
                            gpu_temp,
                            80.,
                            95.,
                            p,
                            cx,
                        )),
                );
        }
        content = content
            .child(Self::storage_section(&resources.disks, p, cx))
            .child(Self::top_apps_section(&resources.top_apps, p, cx));
        content.into_any_element()
    }
}
