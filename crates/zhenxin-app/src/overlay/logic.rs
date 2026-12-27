//! 所有坐标都是虚拟桌面物理像素。独立于 GPUI 和 Win32，便于用合成数据测试。
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn right(self) -> i32 {
        self.x + self.w
    }
    fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let w = self.right().min(other.right()) - x;
        let h = self.bottom().min(other.bottom()) - y;
        (w > 0 && h > 0).then_some(Self { x, y, w, h })
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Auto,
    Folded,
    Expanded,
    Closed,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Layout {
    pub team: Option<Rect>,
    pub folded: bool,
    pub stack: Option<Rect>,
    pub offer: Option<Rect>,
    pub report: Option<Rect>,
}

pub(super) fn layout(
    client: Rect,
    window_left: i32,
    work: Rect,
    dpi: i32,
    mode: Mode,
    report: bool,
    offer: bool,
) -> Layout {
    let mut out = Layout::default();
    let Some(area) = client.intersection(work) else {
        return out;
    };
    let dp = |v: i32| (v * dpi + 48) / 96;
    let margin = dp(10);
    let bottom = area.bottom() - margin;
    let height = area.h - 2 * margin;
    let mut left = area.x + margin;
    if mode != Mode::Closed && height >= dp(136) {
        let outside = window_left - work.x;
        let width = dp(248);
        let fits_inside = area.w >= width + 2 * margin;
        out.folded =
            mode == Mode::Folded || (outside < width && (mode == Mode::Auto || !fits_inside));
        let w = if out.folded { dp(42) } else { width };
        let h = if out.folded { dp(136) } else { dp(454) }.min(height);
        if outside >= w || area.w >= w + 2 * margin {
            let x = if outside >= w { window_left - w } else { left };
            if x >= area.x {
                left = x + w + margin;
            }
            out.team = Some(Rect {
                x,
                y: area.y + (area.h - h) / 2,
                w,
                h,
            });
        }
    }
    let right = area.right() - margin;
    // 空间紧张时让候补/战报优先，分队板临时退成窄条，不改变用户偏好。
    let min_stack = if report && area.w - 2 * margin >= dp(340) {
        dp(340)
    } else {
        dp(176)
    };
    if (report || offer) && right - left < min_stack && out.team.is_some_and(|t| t.x >= area.x) {
        if mode == Mode::Expanded {
            return layout(client, window_left, work, dpi, Mode::Folded, report, offer);
        }
        if area.w - 2 * margin >= min_stack {
            return layout(client, window_left, work, dpi, Mode::Closed, report, offer);
        }
    }
    let offer_h = if offer && height >= dp(108) {
        dp(108)
    } else {
        0
    };
    let available = height - offer_h;
    let report_h = if report && available >= dp(160) && right - left >= dp(340) {
        available.min(dp(446))
    } else {
        0
    };
    if (offer_h > 0 || report_h > 0) && right - left >= dp(176) {
        let w = (right - left).min(dp(if report_h > 0 { 448 } else { 310 }));
        let h = offer_h + report_h;
        let stack = Rect {
            x: right - w,
            y: bottom - h,
            w,
            h,
        };
        out.stack = Some(stack);
        if offer_h > 0 {
            out.offer = Some(Rect {
                h: offer_h,
                ..stack
            });
        }
        if report_h > 0 {
            out.report = Some(Rect {
                y: bottom - report_h,
                h: report_h,
                ..stack
            });
        }
    }
    out
}

#[derive(Default)]
pub(super) struct Countdown {
    remaining: Duration,
    running: Option<Instant>,
}

impl Countdown {
    pub fn new() -> Self {
        Self {
            remaining: Duration::from_secs(25),
            running: None,
        }
    }
    pub fn tick(&mut self, now: Instant, visible: bool, hovered: bool) -> u64 {
        if let Some(last) = self.running.take() {
            self.remaining = self
                .remaining
                .saturating_sub(now.saturating_duration_since(last));
        }
        self.running = (visible && !hovered).then_some(now);
        self.remaining.as_secs() + u64::from(self.remaining.subsec_nanos() != 0)
    }
}

pub(super) fn position(current: Option<&str>, target: &str) -> &'static str {
    match current {
        Some(side @ ("blue" | "red")) if side == target => "就绪",
        Some("blue" | "red") => "换边",
        Some("spectator") => "观战中",
        Some("away") => "未入房",
        _ => "待同步",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WORK: Rect = Rect {
        x: -1920,
        y: -80,
        w: 1920,
        h: 1040,
    };
    const CLIENT: Rect = Rect {
        x: -1580,
        y: 0,
        w: 1280,
        h: 720,
    };

    #[test]
    fn outside_or_tab_then_manual_expansion() {
        let full = layout(CLIENT, CLIENT.x, WORK, 120, Mode::Auto, true, true);
        assert_eq!(full.team.unwrap().right(), CLIENT.x);
        assert_eq!(full.team.unwrap().w, 310);
        let narrow = layout(CLIENT, CLIENT.x, WORK, 144, Mode::Auto, true, true);
        assert!(narrow.folded);
        assert_eq!(narrow.team.unwrap().right(), CLIENT.x);
        let expanded = layout(CLIENT, CLIENT.x, WORK, 144, Mode::Expanded, true, true);
        assert!(expanded.team.unwrap().x >= CLIENT.x);
        assert!(expanded
            .stack
            .unwrap()
            .intersection(expanded.team.unwrap())
            .is_none());
        assert!(
            layout(CLIENT, CLIENT.x, WORK, 96, Mode::Closed, false, false)
                .team
                .is_none()
        );
    }

    #[test]
    fn clipped_windows_stay_inside_work_area_without_covering_offer() {
        for dpi in [96, 120, 144, 192] {
            for x in [-2400, -1920, -1792, -1100, -400] {
                let c = Rect {
                    x,
                    y: 160,
                    h: 1000,
                    ..CLIENT
                };
                let l = layout(c, c.x, WORK, dpi, Mode::Auto, true, true);
                let area = c.intersection(WORK).unwrap();
                let stack = l.stack.unwrap();
                assert_eq!(stack.intersection(area), Some(stack));
                assert!(l.team.is_none_or(|team| team.intersection(stack).is_none()));
                if let Some(report) = l.report {
                    assert_eq!(report.y - stack.y, 108 * dpi / 96);
                    assert_eq!(report.bottom(), stack.bottom());
                }
            }
        }
    }

    #[test]
    fn exterior_uses_frame_edge_and_critical_offer_can_displace_narrow_tab() {
        let l = layout(CLIENT, CLIENT.x - 8, WORK, 96, Mode::Auto, false, false);
        assert_eq!(l.team.unwrap().right(), CLIENT.x - 8);
        let narrow = Rect {
            x: WORK.x,
            w: 212,
            ..CLIENT
        };
        let expanded = layout(narrow, narrow.x, WORK, 96, Mode::Expanded, false, false);
        assert!(expanded.folded);
        assert!(expanded.team.is_some());
        let l = layout(narrow, narrow.x, WORK, 96, Mode::Auto, true, true);
        assert!(l.team.is_none());
        assert_eq!(l.offer, l.stack);
        assert!(l.offer.is_some());
        assert!(l.report.is_none());
    }

    #[test]
    fn minimum_width_report_fits_at_each_dpi_with_offer() {
        for dpi in [96, 120, 144, 192] {
            let dp = |value: i32| (value * dpi + 48) / 96;
            let client = Rect {
                x: WORK.x,
                y: WORK.y,
                w: dp(340) + 2 * dp(10),
                h: WORK.h,
            };
            let l = layout(client, client.x, WORK, dpi, Mode::Expanded, true, true);
            let report = l.report.unwrap();
            assert_eq!(report.w, dp(340));
            assert_eq!(report.intersection(client), Some(report));
            assert_eq!(l.offer.unwrap().bottom(), report.y);
            assert!(l.team.is_none());
        }
    }

    #[test]
    fn timer_only_spends_visible_unpaused_time() {
        let start = Instant::now();
        let mut clock = Countdown::new();
        let mut tick =
            |s, visible, hover| clock.tick(start + Duration::from_secs(s), visible, hover);
        assert_eq!(tick(40, true, false), 25);
        assert_eq!(tick(43, true, true), 22);
        assert_eq!(tick(90, false, false), 22);
        assert_eq!(tick(130, true, false), 22);
        assert_eq!(tick(151, true, false), 1);
        assert_eq!(tick(152, true, false), 0);
        assert_eq!(tick(180, true, false), 0);
    }

    #[test]
    fn unknown_does_not_mean_ready_or_wrong_side() {
        assert_eq!(position(Some("blue"), "blue"), "就绪");
        assert_eq!(position(Some("blue"), "red"), "换边");
        assert_eq!(position(Some("spectator"), "red"), "观战中");
        assert_eq!(position(Some("away"), "blue"), "未入房");
        assert_eq!(position(None, "blue"), "待同步");
        assert_eq!(position(Some("unknown"), "red"), "待同步");
    }
}
