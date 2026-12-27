//! 三处战报共用的全场第一徽标。
use crate::theme::{hex, Palette};
use gpui::assets::{icon_assets, IconName};
use gpui::component::{tooltip::Tooltip, Icon};
use gpui::{
    container_query, div, px, AssetSource, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
};
use zhenxin_core::{HonorKind, MatchHonor};

// 只嵌入徽标用到的额外图标，不需要扩大主窗的 Assets 资源包。
icon_assets!(
    HonorAssets,
    [Coins, Swords, Handshake, Shield, Link2, Cross]
);

const ICON_WIDTH: f32 = 16.;
const MORE_WIDTH: f32 = 20.;
const GAP: f32 = 2.;
const HEIGHT: f32 = 12.;

/// 在布局后按实际宽度折叠，保留一格 `+N` 给剩余项目。
pub(crate) fn strip(
    surface: &str,
    match_key: &str,
    slot: i32,
    honors: &[MatchHonor],
    palette: Palette,
) -> Option<impl IntoElement> {
    if honors.is_empty() {
        return None;
    }
    let mut honors = honors.to_vec();
    honors.sort_by_key(|honor| honor.kind as u8);
    let scope = SharedString::from(format!("honors/{surface}/{match_key}/{slot}"));
    let ideal = icons_width(honors.len());
    let minimum = ideal.min(MORE_WIDTH);
    Some(
        container_query(move |size, _, _| {
            let shown = visible_count(honors.len(), size.width.into());
            let (visible, hidden) = honors.split_at(shown);
            let mut group = div()
                .id(scope)
                .h(px(HEIGHT))
                .flex()
                .items_center()
                .gap(px(GAP))
                .children(visible.iter().map(|&honor| {
                    let style = presentation(honor.kind, palette);
                    tag(ICON_WIDTH)
                        .id(style.id)
                        .bg(style.color.opacity(0.14))
                        .tooltip(move |window, cx| {
                            tooltip(std::slice::from_ref(&honor), palette).build(window, cx)
                        })
                        .child(
                            Icon::default()
                                .data(&style.icon.data())
                                .size(px(12.))
                                .text_color(style.color),
                        )
                }));
            if !hidden.is_empty() {
                let hidden = hidden.to_vec();
                let count = hidden.len();
                group = group.child(
                    tag(MORE_WIDTH)
                        .id(("more", shown))
                        .bg(palette.bg_elevated)
                        .text_color(palette.text_secondary)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(9.))
                        .line_height(px(HEIGHT))
                        .tooltip(move |window, cx| tooltip(&hidden, palette).build(window, cx))
                        .child(format!("+{count}")),
                );
            }
            group
        })
        .w(px(ideal))
        .min_w(px(minimum))
        .flex_shrink(1.)
        .h(px(HEIGHT)),
    )
}

fn tag(width: f32) -> Div {
    div()
        .w(px(width))
        .h(px(HEIGHT))
        .flex_shrink_0()
        .rounded(px(3.))
        .flex()
        .items_center()
        .justify_center()
}

fn icons_width(count: usize) -> f32 {
    count as f32 * ICON_WIDTH + count.saturating_sub(1) as f32 * GAP
}

fn visible_count(count: usize, width: f32) -> usize {
    if icons_width(count) <= width {
        return count;
    }
    (0..count)
        .rev()
        .find(|&shown| shown as f32 * (ICON_WIDTH + GAP) + MORE_WIDTH <= width)
        .unwrap_or(0)
}

/// 普通 GPUI Tooltip 画在当前窗口内，适用于非激活赛后浮窗。
fn tooltip(honors: &[MatchHonor], palette: Palette) -> Tooltip {
    let lines: Vec<_> = honors
        .iter()
        .map(|&honor| description(honor, palette))
        .collect();
    Tooltip::element(move |_, _| {
        div()
            .max_w(px(246.))
            .flex()
            .flex_col()
            .text_size(px(11.))
            .line_height(px(15.))
            .children(lines.iter().cloned().map(|line| div().child(line)))
    })
}

fn description(honor: MatchHonor, palette: Palette) -> String {
    let style = presentation(honor.kind, palette);
    let rank = if honor.tied {
        "全场并列第一"
    } else {
        "全场第一"
    };
    let mut value = honor.value.to_string();
    for i in (1..value.len()).rev().skip(2).step_by(3) {
        value.insert(i, ',');
    }
    format!("{} · {rank} · {value}{}", style.label, style.unit)
}

struct Presentation {
    id: &'static str,
    label: &'static str,
    unit: &'static str,
    color: Hsla,
    icon: HonorIcon,
}

enum HonorIcon {
    BuiltIn(IconName),
    Custom(&'static [u8]),
}

impl HonorIcon {
    fn data(&self) -> std::borrow::Cow<'static, [u8]> {
        match self {
            Self::BuiltIn(icon) => HonorAssets
                .load(&icon.path())
                .ok()
                .flatten()
                .expect("honor icon must be listed in HonorAssets"),
            Self::Custom(svg) => std::borrow::Cow::Borrowed(svg),
        }
    }
}

fn presentation(kind: HonorKind, palette: Palette) -> Presentation {
    use HonorIcon::{BuiltIn, Custom};

    let dark = palette.is_dark;
    let (id, label, unit, color, icon) = match kind {
        HonorKind::Gold => (
            "gold",
            "最高经济",
            " 金币",
            hex(if dark { 0xFACC48 } else { 0x876007 }),
            BuiltIn(IconName::Coins),
        ),
        HonorKind::Farm => (
            "farm",
            "最多补刀",
            " 刀",
            hex(if dark { 0x43D9DD } else { 0x087B82 }),
            Custom(FARM),
        ),
        HonorKind::Kills => (
            "kills",
            "最多击杀",
            " 次",
            hex(if dark { 0xFF7185 } else { 0xC52245 }),
            BuiltIn(IconName::Swords),
        ),
        HonorKind::Assists => (
            "assists",
            "最多助攻",
            " 次",
            hex(if dark { 0x79B1FF } else { 0x235FBF }),
            BuiltIn(IconName::Handshake),
        ),
        HonorKind::DamageTaken => (
            "damage-taken",
            "最多承受伤害",
            "",
            hex(if dark { 0xFFA161 } else { 0x9F4D16 }),
            BuiltIn(IconName::Shield),
        ),
        HonorKind::Control => (
            "control",
            "最长控制",
            "（LCU 原值）",
            hex(if dark { 0xC4A0FF } else { 0x7844B3 }),
            BuiltIn(IconName::Link2),
        ),
        HonorKind::Healing => (
            "healing",
            "最多治疗",
            "",
            hex(if dark { 0x61DDA2 } else { 0x11784B }),
            BuiltIn(IconName::Cross),
        ),
    };
    Presentation {
        id,
        label,
        unit,
        color,
        icon,
    }
}

// GPUI 图标库没有小兵图形，沿用内置描边图标的 24×24 网格。
const FARM: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M4 11a8 8 0 0 1 16 0v2H4zm8-8v5M2.5 13h19M6 14.5v2c0 2.8 2.7 4.8 6 4.8s6-2 6-4.8v-2"/>
</svg>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AccentPreset;

    #[test]
    fn chooses_which_icons_fit_with_overflow() {
        assert_eq!(visible_count(0, 0.), 0);
        assert_eq!(visible_count(1, ICON_WIDTH), 1);
        assert_eq!(visible_count(7, MORE_WIDTH), 0);
        assert_eq!(visible_count(7, 38.), 1);
        assert_eq!(visible_count(7, icons_width(7) - 1.), 5);
        assert_eq!(visible_count(7, icons_width(7)), 7);
    }

    #[test]
    fn overflow_reserves_space_at_every_width() {
        for count in 1..=7 {
            let full = icons_width(count);
            for width in (full.min(MORE_WIDTH) as u32)..=(full as u32) {
                let shown = visible_count(count, width as f32);
                let used = if shown == count {
                    icons_width(shown)
                } else {
                    shown as f32 * (ICON_WIDTH + GAP) + MORE_WIDTH
                };
                assert!(used <= width as f32);
            }
        }
    }

    #[test]
    fn tooltip_keeps_exact_values_and_explains_ties_and_control() {
        let palette = Palette::for_mode(true, AccentPreset::Default);
        let describe = |kind, value, tied| description(MatchHonor { kind, value, tied }, palette);
        assert_eq!(
            describe(HonorKind::Gold, 21442, false),
            "最高经济 · 全场第一 · 21,442 金币"
        );
        assert_eq!(
            describe(HonorKind::Control, 42, true),
            "最长控制 · 全场并列第一 · 42（LCU 原值）"
        );
    }

    #[test]
    fn all_honor_icons_are_embedded_and_have_distinct_ids() {
        let palette = Palette::for_mode(false, AccentPreset::Default);
        let mut ids = std::collections::HashSet::new();
        for kind in [
            HonorKind::Gold,
            HonorKind::Farm,
            HonorKind::Kills,
            HonorKind::Assists,
            HonorKind::DamageTaken,
            HonorKind::Control,
            HonorKind::Healing,
        ] {
            let style = presentation(kind, palette);
            assert!(ids.insert(style.id));
            assert!(style.icon.data().starts_with(b"<svg"));
        }
    }
}
