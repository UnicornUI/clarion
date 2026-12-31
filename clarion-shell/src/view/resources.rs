//! Bar resource chip (CPU / memory / GPU) and its detail card.
use super::*;

fn text(
    value: String,
    size: f32,
    weight: FontWeight,
    color: Hsla,
    cx: &App,
) -> AnyElement {
    div()
        .text_size(px(size))
        .line_height(px(size + 3.))
        .text_color(color)
        .child(menu_text(value, weight, color, cx))
        .into_any_element()
}

fn ring_meter(
    value: Option<f32>,
    color: Hsla,
    track: Hsla,
    size: f32,
    stroke: f32,
) -> AnyElement {
    let fraction = value.unwrap_or(0.).clamp(0., 1.);
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let center = bounds.center();
                let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - stroke / 2.;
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
        ))
        .into_any_element()
}

fn sparkline(history: &[f32], color: Hsla, height: f32) -> AnyElement {
    let values: Vec<f32> = history.iter().copied().map(|value| value.clamp(0., 1.)).collect();
    div()
        .w_full()
        .h(px(height))
        .child(gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                if width <= 0. || height <= 0. {
                    return;
                }
                let y = |value: f32| bounds.top() + px(height - 2. - (height - 4.) * value);
                let mut path = PathBuilder::stroke(px(1.4));
                if values.is_empty() {
                    path.move_to(point(bounds.left() + px(1.), y(0.)));
                    path.line_to(point(bounds.right() - px(1.), y(0.)));
                } else if values.len() == 1 {
                    path.move_to(point(bounds.left() + px(1.), y(values[0])));
                    path.line_to(point(bounds.right() - px(1.), y(values[0])));
                } else {
                    for (index, value) in values.iter().enumerate() {
                        let x = bounds.left()
                            + px(width * index as f32 / (values.len() - 1).max(1) as f32);
                        let point = point(x, y(*value));
                        if index == 0 {
                            path.move_to(point);
                        } else {
                            path.line_to(point);
                        }
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            },
        ))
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

fn format_short_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024. * 1024. * 1024.;
    format!("{:.1}", bytes as f64 / GIB)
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

fn percent_value(value: Option<f32>) -> String {
    value
        .map(|value| format!("{}%", (value.clamp(0., 1.) * 100.).round() as i32))
        .unwrap_or_else(|| "—".into())
}

fn hot_color(value: Option<f32>, threshold: f32, normal: Hsla) -> Hsla {
    if value.is_some_and(|value| value >= threshold) {
        rgb(0xff9f0a).into()
    } else {
        normal
    }
}

/// Graph colours shared by the chip and card: CPU accent, memory green, GPU orange.
pub(super) fn memory_color() -> Hsla {
    rgb(0x30d158).into()
}
pub(super) fn gpu_color() -> Hsla {
    rgb(0xff9f0a).into()
}

fn chip_metric(
    id: &'static str,
    name: &'static str,
    value: Option<f32>,
    color: Hsla,
    hot: f32,
    p: Palette,
    cx: &App,
) -> AnyElement {
    let ink = hot_color(value, hot, p.fg);
    div()
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap(px(4.))
        .child(ring_meter(value, color, p.line.opacity(0.55), 13., 2.))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(3.))
                .child(text(name.into(), 9.5, FontWeight::SEMIBOLD, p.muted, cx))
                .child(text(
                    percent_value(value),
                    11.,
                    FontWeight::MEDIUM,
                    ink,
                    cx,
                )),
        )
        .into_any_element()
}

impl ShellView {
    pub(super) fn bar_resources_chip(
        &self,
        host: &ViewState,
        p: Palette,
        scale: f32,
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
        div()
            .id("menu-resources")
            .debug_selector(|| "menu-resources".into())
            .h_full()
            .flex()
            .items_center()
            .gap(px((10. * scale).round().clamp(8., 14.)))
            .px(px((8. * scale).round().clamp(6., 12.)))
            .mr(px(1.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(move |style| style.bg(p.line))
            .child(chip_metric(
                "resources-chip-cpu",
                "CPU",
                cpu,
                p.accent,
                0.85,
                p,
                cx,
            ))
            .child(chip_metric(
                "resources-chip-mem",
                "内存",
                memory,
                memory_color(),
                0.90,
                p,
                cx,
            ))
            .child(chip_metric(
                "resources-chip-gpu",
                "GPU",
                gpu,
                gpu_color(),
                0.90,
                p,
                cx,
            ))
            .on_click(move |event: &ClickEvent, _, cx| {
                let x = f32::from(event.position().x);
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
    fn resource_tile(
        id: &'static str,
        spark_id: &'static str,
        title: &'static str,
        value: Option<f32>,
        detail: String,
        history: &[f32],
        color: Hsla,
        hot: f32,
        p: Palette,
        cx: &App,
    ) -> AnyElement {
        let ink = hot_color(value, hot, p.fg);
        div()
            .debug_selector(move || id.into())
            .flex_1()
            .min_w_0()
            .rounded(px(16.))
            .border_1()
            .border_color(p.card_line)
            .bg(p.card)
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(ring_meter(value, color, p.line.opacity(0.55), 12., 1.8))
                    .child(text(
                        title.into(),
                        10.5,
                        FontWeight::SEMIBOLD,
                        p.muted,
                        cx,
                    )),
            )
            .child(text(percent_value(value), 21., FontWeight::SEMIBOLD, ink, cx))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text(detail, 9.5, FontWeight::NORMAL, p.muted, cx)),
            )
            .child(
                div()
                    .debug_selector(move || spark_id.into())
                    .w_full()
                    .h(px(26.))
                    .child(sparkline(history, color, 26.)),
            )
            .into_any_element()
    }

    fn resource_detail_row(
        id: &'static str,
        label: &'static str,
        value: String,
        p: Palette,
        cx: &App,
    ) -> AnyElement {
        div()
            .debug_selector(move || id.into())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(text(label.into(), 11., FontWeight::NORMAL, p.muted, cx))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text(value, 11., FontWeight::MEDIUM, p.fg, cx)),
            )
            .into_any_element()
    }

    pub(super) fn resources_panel(&self, host: &ViewState, p: Palette, cx: &App) -> AnyElement {
        let resources = &host.system.resources;
        let available = resources.available;
        let cpu = available.then_some(resources.cpu);
        let memory = (available && resources.memory_total > 0).then(|| resources.memory_fraction());
        let gpu = if available {
            resources.gpu.as_ref()
        } else {
            None
        };
        let gpu_load = gpu.and_then(|gpu| gpu.utilization);
        let memory_detail = if resources.memory_total > 0 {
            format!(
                "{} / {}",
                format_bytes(resources.memory_used),
                format_bytes(resources.memory_total)
            )
        } else {
            "采样中…".into()
        };
        let gpu_detail = match gpu {
            Some(gpu) => match (gpu.memory_used, gpu.memory_total) {
                (Some(used), Some(total)) => {
                    format!("{} / {} GB", format_short_bytes(used), format_short_bytes(total))
                }
                _ => gpu
                    .temperature_c
                    .map(|temp| format!("{temp:.0}°C"))
                    .unwrap_or_else(|| "—".into()),
            },
            None => "未检测到".into(),
        };
        let cpu_detail = match (resources.cpu_freq_ghz, resources.cpu_temp_c) {
            (Some(freq), Some(temp)) => format!("{freq:.1} GHz · {temp:.0}°C"),
            (Some(freq), None) => format!("{freq:.1} GHz"),
            (None, Some(temp)) => format!("{temp:.0}°C"),
            (None, None) => "—".into(),
        };
        let load = if available {
            format!(
                "{:.2} · {:.2} · {:.2}",
                resources.load[0], resources.load[1], resources.load[2]
            )
        } else {
            "—".into()
        };
        let swap = if resources.swap_total > 0 {
            format!(
                "{} / {}",
                format_bytes(resources.swap_used),
                format_bytes(resources.swap_total)
            )
        } else {
            "未启用".into()
        };
        let uptime = if available {
            format_uptime(resources.uptime_secs)
        } else {
            "采样中…".into()
        };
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
        let gpu_name = gpu
            .map(|gpu| gpu.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                if host.system.facts.gpu.is_empty() {
                    "GPU".into()
                } else {
                    host.system.facts.gpu.clone()
                }
            });
        let gpu_line = match gpu {
            Some(gpu) => {
                let mut parts = Vec::new();
                if let (Some(used), Some(total)) = (gpu.memory_used, gpu.memory_total) {
                    parts.push(format!(
                        "显存 {} / {}",
                        format_bytes(used),
                        format_bytes(total)
                    ));
                }
                if let Some(temp) = gpu.temperature_c {
                    parts.push(format!("{temp:.0}°C"));
                }
                if parts.is_empty() {
                    "已检测".into()
                } else {
                    parts.join(" · ")
                }
            }
            None => "当前驱动未报告占用信息".into(),
        };
        macos_controls::control_card(p)
            .debug_selector(|| "resources-card".into())
            .w_full()
            .h_full()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(self.symbol("performance", 16., p))
                    .child(text(
                        "系统资源".into(),
                        14.,
                        FontWeight::SEMIBOLD,
                        p.fg,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .debug_selector(|| "resources-card-uptime".into())
                            .child(text(uptime, 10., FontWeight::NORMAL, p.muted, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .gap(px(8.))
                    .child(Self::resource_tile(
                        "resources-card-cpu",
                        "resources-card-cpu-sparkline",
                        "CPU",
                        cpu,
                        cpu_detail.clone(),
                        &cpu_history,
                        p.accent,
                        0.85,
                        p,
                        cx,
                    ))
                    .child(Self::resource_tile(
                        "resources-card-memory",
                        "resources-card-memory-sparkline",
                        "内存",
                        memory,
                        memory_detail,
                        &memory_history,
                        memory_color(),
                        0.90,
                        p,
                        cx,
                    ))
                    .child(Self::resource_tile(
                        "resources-card-gpu",
                        "resources-card-gpu-sparkline",
                        "GPU",
                        gpu_load,
                        gpu_detail,
                        &gpu_history,
                        gpu_color(),
                        0.90,
                        p,
                        cx,
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "resources-card-gpu-detail".into())
                    .w_full()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(p.card_line)
                    .bg(p.card)
                    .px(px(10.))
                    .py(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(text(gpu_name, 11., FontWeight::SEMIBOLD, p.fg, cx)),
                    )
                    .child(text(gpu_line, 10., FontWeight::NORMAL, p.muted, cx)),
            )
            .child(
                div()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(p.card_line)
                    .bg(p.card)
                    .px(px(10.))
                    .py(px(7.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(Self::resource_detail_row(
                        "resources-card-load",
                        "负载平均",
                        load,
                        p,
                        cx,
                    ))
                    .child(Self::resource_detail_row(
                        "resources-card-cpu-detail",
                        "CPU 频率 / 温度",
                        cpu_detail,
                        p,
                        cx,
                    ))
                    .child(Self::resource_detail_row(
                        "resources-card-swap",
                        "交换空间",
                        swap,
                        p,
                        cx,
                    )),
            )
            .into_any_element()
    }
}
