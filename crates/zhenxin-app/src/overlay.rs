//! 独立 GPUI 工具窗。生命周期由主窗事件泵驱动，主窗最小化到托盘时也要继续 tick。
use crate::community::{OfferBoard, TeamBoard};
use crate::theme::Palette;
use gpui::{App, RenderImage};
use std::{collections::HashMap, sync::Arc};
use zhenxin_core::MatchDetailResponse;

#[cfg(any(windows, test))]
mod logic;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod windows;

#[cfg_attr(not(windows), allow(dead_code))]
pub struct OverlayInput<'a> {
    pub team: Option<&'a TeamBoard>,
    pub roster: &'a crate::state::RosterState,
    pub insights: &'a crate::insights::Insights,
    pub report: Option<&'a MatchDetailResponse>,
    pub offer: Option<&'a OfferBoard>,
    pub me: &'a str,
    pub icons: &'a HashMap<String, Arc<RenderImage>>,
    pub palette: Palette,
    pub is_admin: bool,
    pub in_game: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayAction {
    CloseReport,
    OpenDetail(String, i64),
    Reply(String, String, bool),
}

#[derive(Default)]
pub struct OverlayManager {
    #[cfg(windows)]
    state: windows::State,
}

impl OverlayManager {
    /// 从应用已有的英雄目录刷新名称；不读取磁盘，不发起请求。
    pub fn set_champion_names(&mut self, catalog: &zhenxin_lcu::GameAssetCatalog) {
        #[cfg(windows)]
        self.state.set_champion_names(catalog);
        #[cfg(not(windows))]
        let _ = catalog;
    }

    #[cfg(windows)]
    pub fn tick(&mut self, cx: &mut App, input: OverlayInput<'_>) -> Vec<OverlayAction> {
        self.state.tick(cx, input)
    }

    #[cfg(not(windows))]
    pub fn tick(&mut self, _: &mut App, _: OverlayInput<'_>) -> Vec<OverlayAction> {
        Vec::new()
    }
}
