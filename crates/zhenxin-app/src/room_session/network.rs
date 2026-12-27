use reqwest::Method;
use serde::{de::DeserializeOwned, Serialize};
use zhenxin_core::{RoomIdentity, RoomSessionToken};

use crate::api::{ApiError, ServerClient};

pub(super) const ROOMS: &str = "/api/v2/rooms";

pub(super) struct Network {
    client: ServerClient,
    token: Option<RoomSessionToken>,
    pub unsupported: bool,
}

impl Network {
    pub fn new(client: ServerClient) -> Self {
        Self {
            client,
            token: None,
            unsupported: false,
        }
    }

    pub fn forget_identity(&mut self) {
        self.token = None;
    }

    pub async fn sign_out(&mut self) {
        if self.token.is_some() {
            let _ = self
                .send::<(), ()>(Method::DELETE, "/api/v2/rooms/sessions/me", None)
                .await;
            self.forget_identity();
        }
    }

    async fn issue(&mut self, identity: &RoomIdentity) -> Result<(), ApiError> {
        let result = self
            .client
            .room_request::<RoomSessionToken, _>(
                Method::POST,
                "/api/v2/rooms/sessions",
                Some(identity),
                "",
            )
            .await;
        self.token = Some(match result {
            Ok(token) if !token.token.is_empty() => token,
            Ok(_) => return Err(ApiError::other("服务端返回空房间会话")),
            Err(error) => {
                self.unsupported = error.status == Some(404);
                return Err(error);
            }
        });
        Ok(())
    }

    pub async fn request<T: DeserializeOwned, B: Serialize>(
        &mut self,
        identity: &RoomIdentity,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, ApiError> {
        if self.token.is_none() {
            self.issue(identity).await?;
        }
        let mut result = self.send(method.clone(), path, body).await;
        if result.as_ref().is_err_and(session_rejected) {
            self.forget_identity();
            self.issue(identity).await?;
            result = self.send(method, path, body).await;
        }
        if result.as_ref().is_err_and(|e| e.status == Some(404)) && path == ROOMS {
            self.unsupported = true;
        }
        result
    }

    async fn send<T: DeserializeOwned, B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, ApiError> {
        let token = self
            .token
            .as_ref()
            .ok_or_else(|| ApiError::other("房间会话尚未建立"))?;
        self.client
            .room_request(method, path, body, &token.token)
            .await
    }
}

fn session_rejected(error: &ApiError) -> bool {
    error.status == Some(403) && error.code.as_deref() == Some("ROOM_SESSION_INVALID")
}

pub(super) fn room_path(id: &str, suffix: &str) -> String {
    format!("{ROOMS}/{}{suffix}", urlencoding::encode(id))
}

pub(super) fn status_message(error: &ApiError) -> String {
    // Do not forward server or HTTP diagnostics, which might reflect request values.
    match error.status {
        Some(400) => "房间操作参数无效".into(),
        Some(401) => "房间服务认证失败，请检查访问令牌".into(),
        Some(403) => "房间会话已失效或没有操作权限".into(),
        Some(404) => "房间已不存在".into(),
        Some(409) => "房间状态或评分版本已变化，请刷新后重试".into(),
        Some(429) => "房间服务繁忙，请稍后重试".into(),
        Some(status) => format!("房间请求失败 ({status})"),
        None => "房间请求失败，请检查连接后重试".into(),
    }
}
