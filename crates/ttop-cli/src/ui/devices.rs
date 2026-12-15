//! The `detail` devices panel: GPUs, network and disk rates with graphs, and mounts.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use ttop_core::model::{Gpu, GpuPower, GpuVendor, Rate, Snapshot};

use super::cpu::Usage;
use super::graph::{scaled, Size};
use super::theme::Role;
use super::View;
use crate::app::{HostView, Ring};
use crate::fmt;

/// Widths of a GPU line's VRAM, temperature and power cells, with their gaps.
const EXTRA_W: [usize; 3] = [13, 7, 8];
/// Below this, a rate graph's peak is noise: 1 KiB/s.
const RATE_FLOOR: f32 = 1024.0;

/// Rows the devices panel would like: GPUs, two rate pairs, mounts.
pub(super) fn device_rows_wanted(s: &Snapshot) -> usize {
    s.gpus.len() + 4 + s.mounts.len()
}

fn vendor_name(v: GpuVendor) -> &'static str {
    match v {
        GpuVendor::Nvidia => "NVIDIA",
        GpuVendor::Amd => "AMD",
        GpuVendor::Intel => "Intel",
        GpuVendor::Apple => "Apple",
        GpuVendor::Other => "",
    }
}

/// A readable GPU name from the probe's `<Vendor> GPU <driver> <pci>`; other names as reported.
pub(super) fn gpu_label(g: &Gpu) -> String {
    let parts: Vec<&str> = g.name.split_whitespace().collect();
    let (kind, driver) = match parts.as_slice() {
        [_, kind @ ("GPU" | "NPU"), driver, pci] if pci.contains(':') => (*kind, *driver),
        [_, kind @ ("GPU" | "NPU"), pci] if pci.contains(':') => (*kind, ""),
        _ => return g.name.clone(),
    };
    let model = match (g.vendor, kind, driver) {
        (GpuVendor::Intel, "GPU", "xe") => "Intel Arc".to_string(),
        (GpuVendor::Intel, "GPU", _) => "Intel Graphics".to_string(),
        (GpuVendor::Amd, "GPU", _) => "AMD Radeon".to_string(),
        (v, k, _) => format!("{} {k}", vendor_name(v)).trim().to_string(),
    };
    match driver {
        "" => model,
        d => format!("{model} ({d})"),
    }
}

/// Column widths shared by every GPU line, so their meters line up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GpuCols {
    name: usize,
    meter: usize,
    extras: usize,
}

fn gpu_cols(gpus: &[Gpu], width: usize) -> GpuCols {
    let name = gpus
        .iter()
        .map(|g| gpu_label(g).chars().count())
        .max()
        .unwrap_or(8)
        .clamp(8, 22);
    let base = name + 1 + 5;
    let extras_w = |k: usize| EXTRA_W[..k].iter().sum::<usize>();
    let extras = (0..=EXTRA_W.len())
        .rev()
        .find(|&k| base + 6 + extras_w(k) <= width)
        .unwrap_or(0);
    let meter = width.saturating_sub(base + extras_w(extras)).clamp(4, 20);
    GpuCols {
        name,
        meter,
        extras,
    }
}

fn gpu_extras(g: &Gpu) -> [String; 3] {
    let vram = match (g.vram_used, g.vram_total) {
        (Some(u), Some(t)) => format!("{}/{}", fmt::bytes(u), fmt::bytes(t)),
        (Some(u), None) if u > 0 => fmt::bytes(u),
        _ => String::new(),
    };
    [
        fmt::right(&vram, EXTRA_W[0] - 2),
        fmt::right(
            &g.temp_c.map_or(String::new(), |t| format!("{t:.0}°C")),
            EXTRA_W[1] - 2,
        ),
        fmt::right(
            &g.power_w.map_or(String::new(), |w| format!("{w:.1}W")),
            EXTRA_W[2] - 2,
        ),
    ]
}

/// A network or disk pair: two directions, their rates now and their histories.
struct Rates<'a> {
    label: &'static str,
    marks: [&'static str; 2],
    now: Rate,
    rings: [&'a Ring; 2],
}

impl View<'_> {
    pub(super) fn devices_panel(&self, frame: &mut Frame, area: Rect) {
        let Some(h) = self.app.hosts.get(self.focus) else {
            return;
        };
        let block = self.panel(vec![self.title("gpu · net · disk")]);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mut lines = self.device_lines(h, inner.width as usize);
        lines.truncate(inner.height as usize);
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn device_lines(&self, h: &HostView, width: usize) -> Vec<Line<'static>> {
        let Some(s) = &h.snap else { return Vec::new() };
        let cols = gpu_cols(&s.gpus, width);
        let mut lines: Vec<Line> = s.gpus.iter().map(|g| self.gpu_line(g, cols)).collect();
        let hist = &h.history;
        let net = Rates {
            label: "net",
            marks: ["↓", "↑"],
            now: s.net,
            rings: [&hist.net_rx, &hist.net_tx],
        };
        let disk = Rates {
            label: "disk",
            marks: ["r", "w"],
            now: s.disk_io,
            rings: [&hist.disk_read, &hist.disk_write],
        };
        lines.extend(self.rate_lines(&net, width));
        lines.extend(self.rate_lines(&disk, width));
        lines.extend(self.mount_lines(s, width));
        lines
    }

    fn gpu_line(&self, g: &Gpu, cols: GpuCols) -> Line<'static> {
        let name = self.span(fmt::left(&gpu_label(g), cols.name) + " ", Role::Text);
        if g.power_state == GpuPower::Suspended {
            return Line::from(vec![name, self.span("asleep · not read", Role::Sleep)])
                .patch_style(self.theme.fg(Role::Label));
        }
        let mut spans = vec![name];
        match g.busy_pct {
            Some(b) => {
                spans.extend(self.theme.meter(b, cols.meter));
                spans.push(Span::styled(
                    fmt::right(&format!("{b:.0}%"), 5),
                    self.theme.alarm(b),
                ));
            }
            None => {
                spans.extend(self.theme.empty_meter(cols.meter));
                spans.push(self.span(fmt::right("—", 5), Role::Label));
            }
        }
        for extra in gpu_extras(g).into_iter().take(cols.extras) {
            spans.push(self.span(format!("  {extra}"), Role::Text));
        }
        Line::from(spans)
    }

    /// Two lines, one per direction, sharing one scale so they compare.
    fn rate_lines(&self, r: &Rates, width: usize) -> Vec<Line<'static>> {
        let graph_w = width.saturating_sub(16);
        let values = r.rings.map(|ring| ring.last(graph_w * 2));
        let peak = values.iter().flatten().copied().fold(RATE_FLOOR, f32::max);
        let now = [r.now.read_bps, r.now.write_bps];
        (0..2)
            .map(|i| {
                let label = if i == 0 { r.label } else { "" };
                let mut spans = vec![
                    self.span(
                        format!("{} {} ", fmt::left(label, 4), r.marks[i]),
                        Role::Label,
                    ),
                    self.span(fmt::right(&fmt::rate(now[i]), 8) + " ", Role::Text),
                ];
                let size = Size {
                    width: graph_w,
                    height: 1,
                };
                let graph = self.theme.rate_graph(&scaled(&values[i], peak), size);
                spans.extend(graph.into_iter().flat_map(|l| l.spans));
                Line::from(spans)
            })
            .collect()
    }

    fn mount_lines(&self, s: &Snapshot, width: usize) -> Vec<Line<'static>> {
        let label_w = s
            .mounts
            .iter()
            .map(|m| m.path.chars().count())
            .max()
            .unwrap_or(4)
            .clamp(4, 14);
        s.mounts
            .iter()
            .map(|m| {
                self.usage_line(&Usage {
                    label: m.path.clone(),
                    label_w,
                    used: m.used,
                    total: m.total,
                    width,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(name: &str, vendor: GpuVendor) -> Gpu {
        Gpu {
            name: name.into(),
            vendor,
            ..Gpu::default()
        }
    }

    #[test]
    fn gpus_get_readable_names() {
        let label = |n, v| gpu_label(&gpu(n, v));
        assert_eq!(
            label("Intel GPU xe 06:00.0", GpuVendor::Intel),
            "Intel Arc (xe)"
        );
        assert_eq!(
            label("Amd GPU amdgpu 0d:00.0", GpuVendor::Amd),
            "AMD Radeon (amdgpu)"
        );
        assert_eq!(
            label("Amd NPU amdxdna c5:00.1", GpuVendor::Amd),
            "AMD NPU (amdxdna)"
        );
        assert_eq!(
            label("Nvidia GPU nvidia 01:00.0", GpuVendor::Nvidia),
            "NVIDIA GPU (nvidia)"
        );
        assert_eq!(label("Other GPU 00:02.0", GpuVendor::Other), "GPU");
        assert_eq!(
            label("NVIDIA GeForce GT 740M", GpuVendor::Nvidia),
            "NVIDIA GeForce GT 740M"
        );
        assert_eq!(
            label("Apple GPU 1398 MHz", GpuVendor::Apple),
            "Apple GPU 1398 MHz"
        );
    }

    #[test]
    fn narrow_panels_drop_gpu_extras_before_the_meter() {
        let gpus = [gpu("Amd GPU amdgpu 0d:00.0", GpuVendor::Amd)];
        assert_eq!(
            gpu_cols(&gpus, 78),
            GpuCols {
                name: 19,
                meter: 20,
                extras: 3
            }
        );
        assert_eq!(gpu_cols(&gpus, 38).extras, 0);
    }
}
