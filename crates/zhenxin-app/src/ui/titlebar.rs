//! 融合无边框 Windows 标题导航栏组件。
//!
//! 复用 `gpui::component::TitleBar` 的拖动、双击最大化及原生窗口控制按钮区域。
//! 左侧顺序严格为：Logo + 应用名（+ 离线快照徽章）→ 左侧边栏收起按钮 → 主导航标签；
//! 右侧为更新入口、右侧抽屉折叠开关与明暗外观切换。

use crate::config::ThemePreference;
use crate::state::{NavTab, UpdatePhase, UpdateState};
use crate::theme::{DensityMetrics, Palette};
use crate::updater::{InstallKind, CURRENT_VERSION};
use gpui::component::spinner::Spinner;
use gpui::component::tooltip::Tooltip;
use gpui::component::{Icon, IconName, Sizable as _, TitleBar};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, img, px, relative, App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, RenderImage, StatefulInteractiveElement as _, Styled as _,
    Window,
};
use gpui_rsx::rsx;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateAction {
    Check,
    Install,
    OpenRelease,
}

fn update_action(update: &UpdateState, install_kind: &InstallKind) -> Option<UpdateAction> {
    match update.phase {
        UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing => None,
        UpdatePhase::Available | UpdatePhase::Error if update.release.is_some() => {
            if install_kind.is_installed()
                && update.release.as_ref().is_some_and(|r| r.can_install())
            {
                Some(UpdateAction::Install)
            } else {
                Some(UpdateAction::OpenRelease)
            }
        }
        UpdatePhase::Idle | UpdatePhase::UpToDate | UpdatePhase::Available | UpdatePhase::Error => {
            Some(UpdateAction::Check)
        }
    }
}

fn download_progress(update: &UpdateState) -> Option<f32> {
    update
        .total_bytes
        .filter(|&total| total > 0)
        .map(|total| (update.downloaded_bytes.min(total) as f64 / total as f64) as f32)
}

fn update_tooltip(
    update: &UpdateState,
    install_kind: &InstallKind,
    action: Option<UpdateAction>,
) -> Vec<String> {
    let mut lines = vec![format!("当前版本 v{CURRENT_VERSION}")];
    if let Some(release) = update.release.as_ref() {
        lines.push(format!("最新版本 v{}", release.version));
    }
    match update.phase {
        UpdatePhase::Idle => {}
        UpdatePhase::Checking => lines.push("正在检查更新…".into()),
        UpdatePhase::UpToDate => lines.push(
            update
                .message
                .clone()
                .unwrap_or_else(|| format!("最新版本 v{CURRENT_VERSION}")),
        ),
        UpdatePhase::Available => {}
        UpdatePhase::Downloading => lines.push(if let Some(progress) = download_progress(update) {
            format!("正在下载安装包 · {:.0}%", progress * 100.)
        } else {
            format!(
                "正在下载安装包 · 已下载 {:.1} MiB",
                update.downloaded_bytes as f64 / 1_048_576.
            )
        }),
        UpdatePhase::Installing => lines.push("正在启动安装程序…".into()),
        UpdatePhase::Error if update.error.is_none() => lines.push("更新失败".into()),
        UpdatePhase::Error => {}
    }
    if action == Some(UpdateAction::OpenRelease) {
        lines.push(
            install_kind
                .block_reason()
                .unwrap_or("缺少可信的官方摘要或签名清单，无法一键安装。")
                .to_string(),
        );
    }
    if let Some(error) = update.error.as_deref() {
        lines.push(format!("错误：{error}"));
    }
    if let Some(action) = action {
        let retry = update.phase == UpdatePhase::Error || update.error.is_some();
        let label = match action {
            UpdateAction::Check if retry => "点击重试检查",
            UpdateAction::Check if update.phase == UpdatePhase::UpToDate => "点击重新检查",
            UpdateAction::Check => "点击检查更新",
            UpdateAction::Install if retry => "点击重试下载并安装",
            UpdateAction::Install => "点击下载并安装",
            UpdateAction::OpenRelease if retry => "点击重试打开官方发布页",
            UpdateAction::OpenRelease => "点击打开官方发布页",
        };
        lines.push(label.into());
    }
    lines
}

fn update_button(
    update: &UpdateState,
    install_kind: &InstallKind,
    palette: Palette,
    density: DensityMetrics,
    on_update: impl Fn(UpdateAction, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let action = update_action(update, install_kind);
    let lines = update_tooltip(update, install_kind, action);
    let busy = action.is_none();
    let failed = !busy && (update.phase == UpdatePhase::Error || update.error.is_some());
    let (icon, color, bg) = match update.phase {
        _ if failed => (IconName::TriangleAlert, palette.red, palette.red_soft),
        UpdatePhase::Idle => (
            IconName::RefreshCw,
            palette.text_secondary,
            palette.bg_chrome,
        ),
        UpdatePhase::Checking | UpdatePhase::Installing | UpdatePhase::Downloading => {
            (IconName::LoaderCircle, palette.blue, palette.blue_soft)
        }
        UpdatePhase::UpToDate => (IconName::Check, palette.green, palette.green_soft),
        UpdatePhase::Available => (IconName::ArrowDown, palette.amber, palette.amber_soft),
        UpdatePhase::Error => (IconName::TriangleAlert, palette.red, palette.red_soft),
    };
    let btn_size = if density.is_compact { 26. } else { 30. };
    let icon_size = px(if density.is_compact { 14. } else { 15. });
    let glyph = if busy {
        Spinner::new()
            .icon(icon)
            .with_size(icon_size)
            .color(color)
            .into_any_element()
    } else {
        Icon::new(icon)
            .size(icon_size)
            .text_color(color)
            .into_any_element()
    };

    div()
        .id("tb-update")
        .relative()
        .size(px(btn_size))
        .flex_shrink_0()
        .rounded(px(density.radius))
        .flex()
        .items_center()
        .justify_center()
        .bg(bg)
        .border_1()
        .border_color(palette.border)
        .when(!busy, |el| {
            el.cursor_pointer().hover(move |s| s.border_color(color))
        })
        .tooltip(move |window, cx| {
            let lines = lines.clone();
            Tooltip::element(move |_, _| {
                div()
                    .max_w(px(300.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(lines.iter().cloned().map(|line| div().child(line)))
            })
            .build(window, cx)
        })
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            if let Some(action) = action {
                on_update(action, window, cx);
            }
        })
        .child(glyph)
        .when(update.phase == UpdatePhase::Available && !failed, |el| {
            el.child(
                div()
                    .absolute()
                    .right(px(3.))
                    .top(px(3.))
                    .size(px(6.))
                    .rounded(px(3.))
                    .bg(palette.red),
            )
        })
        .when(update.phase == UpdatePhase::Downloading, |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(4.))
                    .right(px(4.))
                    .bottom(px(3.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(palette.border_strong)
                    .when_some(download_progress(update), |track, progress| {
                        track.child(
                            div()
                                .w(relative(progress))
                                .h_full()
                                .rounded(px(1.))
                                .bg(color),
                        )
                    }),
            )
        })
}

fn nav_tabs(show_admin: bool) -> Vec<NavTab> {
    let mut tabs = vec![
        NavTab::Record,
        NavTab::CustomMatches,
        NavTab::Matchups,
        NavTab::Roster,
        NavTab::Room,
    ];
    if show_admin {
        tabs.push(NavTab::Admin);
    }
    tabs.push(NavTab::Settings);
    tabs
}

fn tb_icon_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    active: bool,
    tip: Option<&'static str>,
    palette: Palette,
    density: DensityMetrics,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let btn_size = if density.is_compact { 26.0 } else { 30.0 };
    let icon_size = if density.is_compact { 14.0 } else { 15.0 };
    div()
        .id(id)
        .w(px(btn_size))
        .h(px(btn_size))
        .rounded(px(density.radius))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(if active {
            palette.accent_soft
        } else {
            palette.bg_chrome
        })
        .border_1()
        .border_color(if active {
            palette.accent
        } else {
            palette.border
        })
        .text_color(if active {
            palette.accent
        } else {
            palette.text_secondary
        })
        .hover(move |s| s.bg(palette.bg_hover).text_color(palette.text_primary))
        .when_some(tip, |el, text| {
            el.tooltip(move |window, cx| Tooltip::new(text).build(window, cx))
        })
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(Icon::new(icon).size(px(icon_size)))
}

/// 渲染融合标题导航栏（舒适 48px / 紧凑 42px）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_titlebar(
    app_icon: Option<&Arc<RenderImage>>,
    active_tab: NavTab,
    has_lobby: bool,
    show_admin: bool,
    rail_open: bool,
    dock_open: bool,
    palette: Palette,
    density: DensityMetrics,
    theme_pref: ThemePreference,
    is_dark: bool,
    offline_badge: bool,
    on_select_tab: impl Fn(NavTab, &mut Window, &mut App) + Clone + 'static,
    on_toggle_rail: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_dock: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_theme: impl Fn(&mut Window, &mut App) + 'static,
    update: &UpdateState,
    install_kind: &InstallKind,
    on_update: impl Fn(UpdateAction, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let logo_size = if density.is_compact { 20.0 } else { 22.0 };
    let logo_el = if let Some(icon) = app_icon {
        img(icon.clone())
            .w(px(logo_size))
            .h(px(logo_size))
            .rounded(px(density.radius))
            .into_any_element()
    } else {
        div()
            .w(px(logo_size))
            .h(px(logo_size))
            .rounded(px(density.radius))
            .bg(palette.accent)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(density.fs_xs))
            .font_weight(FontWeight::BOLD)
            .text_color(palette.accent_fg)
            .child("Z")
            .into_any_element()
    };

    let nav_px = if density.is_compact { 7.0 } else { 9.0 };
    let nav_el: Div = div()
        .flex()
        .items_center()
        .h(px(density.titlebar_h))
        .gap(px(2.0))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .children(nav_tabs(show_admin).into_iter().map(|tab| {
            let is_active = tab == active_tab;
            let show_dot = tab == NavTab::Room && has_lobby;
            let cb = on_select_tab.clone();
            div()
                .id(("tb-nav", tab as usize))
                .h_full()
                .px(px(nav_px))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .border_b_2()
                .border_color(if is_active {
                    palette.accent
                } else {
                    palette.bg_chrome
                })
                .text_size(px(density.fs_sm))
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_active {
                    palette.accent
                } else {
                    palette.text_secondary
                })
                .when(!is_active, |el| {
                    el.hover(|s| s.bg(palette.bg_hover).text_color(palette.text_primary))
                })
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cb(tab, window, cx);
                })
                .child(tab.label())
                .when(show_dot, |el| {
                    el.child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(palette.green),
                    )
                })
                .when(tab == NavTab::Admin, |el| {
                    el.child(
                        div()
                            .px(px(4.0))
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .bg(palette.amber_soft)
                            .text_size(px((density.fs_xs - 1.5).max(9.5)))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.amber)
                            .child("核"),
                    )
                })
        }));

    let rail_toggle = tb_icon_btn(
        "tb-rail-toggle",
        if rail_open {
            IconName::PanelLeftClose
        } else {
            IconName::PanelLeftOpen
        },
        rail_open,
        Some(if rail_open {
            "收起左侧玩家列表"
        } else {
            "展开左侧玩家列表"
        }),
        palette,
        density,
        on_toggle_rail,
    );
    let dock_toggle = tb_icon_btn(
        "tb-dock-toggle",
        if dock_open {
            IconName::PanelRightClose
        } else {
            IconName::PanelRightOpen
        },
        dock_open,
        Some(if dock_open {
            "收起右侧房间与好友栏"
        } else {
            "展开右侧房间与好友栏"
        }),
        palette,
        density,
        on_toggle_dock,
    );
    let (theme_icon, theme_tip, theme_active) = match theme_pref {
        ThemePreference::System => (
            IconName::Palette,
            if is_dark {
                "外观：跟随系统（当前深色，点击切换为浅色）"
            } else {
                "外观：跟随系统（当前浅色，点击切换为浅色）"
            },
            true,
        ),
        ThemePreference::Light => (IconName::Sun, "外观：浅色（点击切换为深色）", false),
        ThemePreference::Dark => (IconName::Moon, "外观：深色（点击切换为跟随系统）", false),
    };
    let theme_toggle = tb_icon_btn(
        "tb-theme-toggle",
        theme_icon,
        theme_active,
        Some(theme_tip),
        palette,
        density,
        on_toggle_theme,
    );

    let brand = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0()
        .child(logo_el)
        .child(
            div()
                .text_size(px(density.fs_base))
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("ZhenxinHex"),
        )
        .when(offline_badge, |el| {
            el.child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(palette.amber_soft)
                    .text_size(px((density.fs_xs - 1.0).max(10.0)))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.amber)
                    .child("离线快照"),
            )
        });

    let left_group = rsx! {
        <div class="flex items-center min-w-0" gap={px(10.0)} pl={px(8.0)}>
            {brand}
            {rail_toggle}
            <div w={px(1.0)} h={px(16.0)} bg={palette.border} />
            {nav_el}
        </div>
    };

    let update = update_button(update, install_kind, palette, density, on_update);
    let right_group = rsx! {
        <div class="flex items-center flex-shrink-0" gap={px(6.0)} pr={px(8.0)} occlude>
            {update}
            {dock_toggle}
            {theme_toggle}
        </div>
    };

    TitleBar::new()
        .h(px(density.titlebar_h))
        .bg(palette.bg_chrome)
        .border_b_1()
        .border_color(palette.border)
        .text_color(palette.text_primary)
        .child(left_group)
        .child(right_group)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ReleaseInfo;
    use crate::updater::InstallScope;

    fn installed() -> InstallKind {
        InstallKind::Installed {
            scope: InstallScope::CurrentUser,
            install_dir: Default::default(),
            exe_path: Default::default(),
        }
    }

    fn available(verified: bool) -> UpdateState {
        UpdateState {
            phase: UpdatePhase::Available,
            release: Some(ReleaseInfo {
                version: "20.1.0".into(),
                signed_sha256: verified.then(|| "test-digest".into()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn available_installs_only_when_the_release_and_install_kind_allow_it() {
        assert_eq!(
            update_action(&available(true), &installed()),
            Some(UpdateAction::Install)
        );
        assert_eq!(
            update_action(&available(false), &installed()),
            Some(UpdateAction::OpenRelease)
        );
        for kind in [
            InstallKind::Portable {
                exe_path: Default::default(),
            },
            InstallKind::Ambiguous {
                exe_path: Default::default(),
            },
        ] {
            assert_eq!(
                update_action(&available(true), &kind),
                Some(UpdateAction::OpenRelease)
            );
        }
        let official = UpdateState {
            phase: UpdatePhase::Available,
            release: Some(ReleaseInfo {
                official_verified: true,
                sha256_url: Some("test-url".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            update_action(&official, &installed()),
            Some(UpdateAction::Install)
        );
    }

    #[test]
    fn busy_disables_actions_and_error_retries_the_operation() {
        let kind = installed();
        let mut update = available(true);
        for phase in [
            UpdatePhase::Checking,
            UpdatePhase::Downloading,
            UpdatePhase::Installing,
        ] {
            update.phase = phase;
            assert_eq!(update_action(&update, &kind), None);
        }
        update.phase = UpdatePhase::Error;
        assert_eq!(update_action(&update, &kind), Some(UpdateAction::Install));
        update.release.as_mut().unwrap().signed_sha256 = None;
        assert_eq!(
            update_action(&update, &kind),
            Some(UpdateAction::OpenRelease)
        );
        update.release = None;
        for phase in [UpdatePhase::Error, UpdatePhase::Idle, UpdatePhase::UpToDate] {
            update.phase = phase;
            assert_eq!(update_action(&update, &kind), Some(UpdateAction::Check));
        }
    }

    #[test]
    fn tooltip_explains_download_progress_and_failure() {
        let mut update = available(true);
        update.phase = UpdatePhase::Downloading;
        update.downloaded_bytes = 524_288;
        assert_eq!(download_progress(&update), None);
        let lines = update_tooltip(&update, &installed(), None);
        assert!(lines.iter().any(|s| s.contains("0.5 MiB")));
        assert!(!lines.iter().any(|s| s.contains("点击")));
        update.total_bytes = Some(0);
        assert_eq!(download_progress(&update), None);
        update.total_bytes = Some(1_048_576);
        assert_eq!(download_progress(&update), Some(0.5));
        update.downloaded_bytes = u64::MAX;
        assert_eq!(download_progress(&update), Some(1.));

        update.phase = UpdatePhase::Error;
        update.error = Some("校验失败".into());
        let lines = update_tooltip(&update, &installed(), Some(UpdateAction::Install));
        assert!(lines.iter().any(|s| s.contains(CURRENT_VERSION)));
        assert!(lines.iter().any(|s| s.contains("20.1.0")));
        assert!(lines.iter().any(|s| s.contains("校验失败")));
        assert_eq!(lines.last().map(String::as_str), Some("点击重试下载并安装"));

        let mut update = available(false);
        update.error = Some("未能打开浏览器".into());
        let kind = installed();
        let lines = update_tooltip(&update, &kind, update_action(&update, &kind));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("点击重试打开官方发布页")
        );
    }
}
