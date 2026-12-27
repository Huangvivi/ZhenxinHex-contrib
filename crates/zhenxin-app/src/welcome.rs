//! 首次连接引导。界面借用设置输入，验证通过后由主窗口保存。

use crate::api::{ApiError, ServerClient};
use crate::theme::{hexa, DensityMetrics, Palette};
use crate::views::ActionCb;
use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{Input, InputContentType, InputState};
use gpui::component::{Disableable as _, Sizable as _};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _,
};
use std::net::Ipv4Addr;
use url::{Host, Url};
use zhenxin_core::AuthRole;

/// 挂在窗口根布局的最后一层，父容器需为 `relative`。
/// 令牌输入沿用设置页创建时的遮罩状态。`error` 只接收面向用户的安全文案。
#[allow(clippy::too_many_arguments)]
pub(crate) fn render(
    server: &Entity<InputState>,
    token: &Entity<InputState>,
    busy: bool,
    error: Option<&str>,
    palette: Palette,
    density: DensityMetrics,
    on_connect: ActionCb,
    on_skip: ActionCb,
) -> impl IntoElement {
    let pad = density.pad_card + density.gap_sm;
    let connect_token = token.clone();
    let skip_token = token.clone();
    let server_input = Input::new(server)
        .aria_label("服务端地址")
        .h(px(density.input_h))
        .disabled(busy);
    let token_input = Input::new(token)
        .aria_label("成员访问令牌")
        .content_type(InputContentType::Password)
        .h(px(density.input_h))
        .disabled(busy)
        .when(!busy, |input| input.mask_toggle());

    let skip = Button::new("welcome-skip")
        .label("稍后设置")
        .disabled(busy)
        .when(density.is_compact, |button| button.small())
        .on_click(move |_, window, cx| {
            skip_token.update(cx, |state, cx| state.set_masked(true, window, cx));
            on_skip(window, cx);
        });
    let connect = Button::new("welcome-connect")
        .primary()
        .label(if busy {
            "正在校验…"
        } else if error.is_some() {
            "重新连接"
        } else {
            "连接服务器"
        })
        .disabled(busy)
        .when(density.is_compact, |button| button.small())
        .on_click(move |_, window, cx| {
            connect_token.update(cx, |state, cx| state.set_masked(true, window, cx));
            on_connect(window, cx);
        });

    let card = div()
        .id("welcome-card")
        .w_full()
        .max_w(px(if density.is_compact { 420.0 } else { 460.0 }))
        .max_h(relative(1.0))
        .overflow_y_scroll()
        .rounded(px(density.radius_lg))
        .border_1()
        .border_color(palette.border_strong)
        .bg(palette.bg_card)
        .shadow_xl()
        .child(
            div()
                .p(px(pad))
                .flex()
                .flex_col()
                .gap(px(density.gap))
                .text_color(palette.text_primary)
                .child(
                    div()
                        .text_size(px(density.fs_hero))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("欢迎使用 ZhenxinHex"),
                )
                .child(
                    div()
                        .text_size(px(density.fs_base))
                        .text_color(palette.text_secondary)
                        .child("请向房主或管理员索取服务端地址和成员令牌。"),
                )
                .child(field("服务端地址", server_input, density))
                .child(field("成员访问令牌", token_input, density))
                .child(
                    div()
                        .text_size(px(density.fs_sm))
                        .text_color(palette.text_muted)
                        .child("连接后默认自动同步对局记录，可在设置中关闭。"),
                )
                .when_some(error.filter(|_| !busy), |el, error| {
                    el.child(
                        div()
                            .rounded(px(density.radius))
                            .bg(palette.red_soft)
                            .p(px(density.gap_sm))
                            .text_color(palette.red)
                            .text_size(px(density.fs_sm))
                            .child(error.to_owned()),
                    )
                })
                .child(
                    div()
                        .pt(px(density.gap_sm))
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(density.gap_sm))
                        .child(skip)
                        .child(connect),
                ),
        );

    div()
        .id("welcome-modal")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .bg(hexa(0x000000, if palette.is_dark { 0.52 } else { 0.35 }))
        .p(px(density.pad_page))
        .flex()
        .items_center()
        .justify_center()
        .child(card)
}

fn field(label: &'static str, input: Input, density: DensityMetrics) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(density.gap_sm))
        .text_size(px(density.fs_sm))
        .child(div().font_weight(FontWeight::MEDIUM).child(label))
        .child(input)
}

/// 仅允许明确的 HTTP(S) 根地址或部署路径前缀。返回值可直接交给设置保存流程。
pub(crate) fn validate(url: &str, token: &str) -> Result<(String, String), String> {
    let url = url.trim();
    let token = token.trim();
    let Some((scheme, address)) = url.split_once("://") else {
        return Err("请输入以 https:// 或 http:// 开头的服务端地址。".into());
    };
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || url
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return Err("服务端地址格式无效，请输入完整的 HTTP(S) 地址。".into());
    }
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err("服务端地址缺少主机名或 IP。".into());
    }
    let parsed = Url::parse(url).map_err(|_| "服务端地址无效，请检查主机名与端口。")?;
    if authority.contains('@')
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("服务端地址不能包含用户名、密码、查询参数或片段。".into());
    }
    let host = parsed.host().ok_or("服务端地址缺少主机名或 IP。")?;
    if parsed.scheme() == "http" && !local_host(host) {
        return Err("远程服务端请使用 HTTPS。本机和内网地址可以使用 HTTP。".into());
    }
    if token.is_empty() {
        return Err("请输入房主或管理员提供的成员令牌。".into());
    }
    if !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("成员令牌包含空白或无效字符，请重新复制完整令牌。".into());
    }
    Ok((
        parsed.as_str().trim_end_matches('/').to_owned(),
        token.to_owned(),
    ))
}

fn local_host(host: Host<&str>) -> bool {
    match host {
        Host::Ipv4(ip) => local_ipv4(ip),
        Host::Ipv6(ip) => ip.to_ipv4_mapped().map_or_else(
            || ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
            local_ipv4,
        ),
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
    }
}

fn local_ipv4(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || (first == 100 && (64..=127).contains(&second))
}

/// 使用独立客户端校验草稿。调用方应在 Tokio 运行时执行，成功后再保存同一份地址和令牌。
pub(crate) async fn verify(url: &str, token: &str) -> Result<(), String> {
    let (url, token) = validate(url, token)?;
    let client = ServerClient::new(url, token).map_err(|_| "无法启动连接校验，请重试。")?;
    verify_client(&client).await
}

async fn verify_client(client: &ServerClient) -> Result<(), String> {
    let identity = client.whoami().await.map_err(|err| verify_error(&err))?;
    // 与常规连接校验兼容，普通入口接受 Member 和 Admin。V2 路径检查协议，
    // `version` 是服务端发布版本，只检查其格式，不要求与客户端版本相同。
    match identity.role {
        AuthRole::Member | AuthRole::Admin => {}
    }
    semver::Version::parse(identity.version.trim())
        .map(|_| ())
        .map_err(|_| "服务端版本信息不兼容，请向房主确认服务端版本。".into())
}

fn verify_error(err: &ApiError) -> String {
    // 只展示固定文案。远端响应正文、地址和 reqwest 错误文本都可能包含凭据。
    match err.status {
        Some(401) => "成员令牌未通过验证，请核对后重试。",
        Some(403) => "服务端拒绝了访问，请向房主确认令牌权限。",
        Some(404 | 405) => "地址未提供 ZhenxinHex V2 鉴权接口，请检查地址或服务端版本。",
        Some(426) => "客户端版本过低，请更新 ZhenxinHex 后重试。",
        Some(300..=399) => "服务端返回了重定向，请填写最终的服务端地址。",
        Some(408 | 504) => "连接超时，请检查网络后重试。",
        Some(429) => "请求过于频繁，请稍后重试。",
        Some(500..=599) => "服务端暂时不可用，请稍后重试。",
        Some(_) => "服务端拒绝了连接校验，请检查地址或联系房主。",
        None if err.retryable && err.message == "连接服务端超时，请检查网络或地址" => {
            "连接超时，请检查网络后重试。"
        }
        None if err.retryable => "无法连接到服务端，请检查地址、网络或证书后重试。",
        None => "服务端响应格式不兼容，请确认地址和服务端版本。",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Request, http::StatusCode, routing::get, Json, Router};
    use serde_json::json;
    use zhenxin_core::ScoringConfig;

    const TOKEN: &str = "synthetic-test-token";

    #[test]
    fn normalizes_address_and_token() {
        assert_eq!(
            validate(" HTTPS://EXAMPLE.COM:443/zhenxin/// ", " demo-token \n").unwrap(),
            ("https://example.com/zhenxin".into(), "demo-token".into())
        );
        for address in [
            "http://localhost:8787",
            "http://127.0.0.1:8787",
            "http://192.168.1.3",
            "http://100.64.0.1",
            "http://zhenxin.local",
            "http://[::1]",
            "http://[fd00::12]",
        ] {
            assert!(validate(address, TOKEN).is_ok(), "{address}");
        }
    }

    #[test]
    fn rejects_unsafe_addresses_and_invalid_tokens_without_echoing_them() {
        for address in [
            "",
            "https:example.com",
            "https:///example.com",
            "file:///localhost",
            "http://example.com",
            "http://192.168.0.1.example.com",
            "http://localhost.example.com",
            "https://alice:example-secret@example.com",
            "https://@example.com",
            "https://example.com/?token=example-secret",
            "https://example.com/#",
            "https://localhost\\example.com",
            "https://exam\nple.com",
            "https://example.com:65536",
        ] {
            assert!(!validate(address, TOKEN)
                .unwrap_err()
                .contains("example-secret"));
        }
        for token in ["", "a b", "a\r\nx-evil:1", "a\u{007f}", "令牌"] {
            assert!(validate("https://example.com", token).is_err());
        }
    }

    #[test]
    fn verification_errors_use_only_trusted_classification() {
        for (status, retryable, expected) in [
            (Some(401), false, "令牌未通过"),
            (Some(403), false, "令牌权限"),
            (Some(426), false, "版本过低"),
            (Some(404), false, "V2"),
            (Some(301), false, "重定向"),
            (Some(504), true, "超时"),
            (Some(429), true, "频繁"),
            (Some(503), true, "暂时不可用"),
            (None, true, "无法连接"),
            (None, false, "响应格式不兼容"),
        ] {
            let message = verify_error(&ApiError {
                status,
                retryable,
                message: TOKEN.into(),
                code: Some(TOKEN.into()),
            });
            assert!(message.contains(expected));
            assert!(!message.contains(TOKEN));
        }
        let timeout = ApiError::retryable_network("连接服务端超时，请检查网络或地址");
        assert!(verify_error(&timeout).contains("超时"));
    }

    async fn mock_whoami(status: StatusCode, data: serde_json::Value) -> Result<(), String> {
        let app = Router::new().route(
            "/api/v2/auth/whoami",
            get(move |req: Request| async move {
                assert_eq!(req.headers()["authorization"], format!("Bearer {TOKEN}"));
                (status, Json(data))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = ServerClient::loopback(listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let result = verify_client(&client).await;
        server.abort();
        result
    }

    #[tokio::test]
    async fn verifies_typed_identity_and_rejects_invalid_version_or_role() {
        for (role, version, valid) in [
            ("member", "0.4.0", true),
            ("admin", "0.5.0-rc.1", true),
            ("member", "", false),
            ("viewer", "0.4.0", false),
        ] {
            let result = mock_whoami(
                StatusCode::OK,
                json!({ "role": role, "version": version, "config": ScoringConfig::default() }),
            )
            .await;
            assert_eq!(result.is_ok(), valid);
        }
    }

    #[tokio::test]
    async fn rejects_unauthorized_response_without_echoing_response_body() {
        let error = mock_whoami(StatusCode::UNAUTHORIZED, json!({ "message": TOKEN }))
            .await
            .unwrap_err();
        assert!(error.contains("成员令牌未通过验证"));
        assert!(!error.contains(TOKEN));
    }
}
