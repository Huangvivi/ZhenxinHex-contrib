use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("口令无效或缺失")]
    Unauthorized,
    #[error("需要管理员权限")]
    Forbidden,
    #[error("房间会话无效或已过期")]
    RoomSession,
    #[error("没有执行此房间操作的权限")]
    RoomPermission,
    #[error("房间服务繁忙，请稍后重试")]
    RoomCapacity,
    #[error("未找到记录")]
    Missing,
    #[error("{0}")]
    Bad(String),
    #[error("当前为 V1 只读快照，发布 V2 后可查看敌友胜率")]
    LegacySnapshotUnsupported,
    #[error("名称或账号已存在，或数据约束冲突")]
    Conflict,
    #[error("{0}")]
    ConflictMsg(String),
    #[error("数据库操作失败：{0}")]
    Sql(#[from] rusqlite::Error),
    #[error("数据编解码失败：{0}")]
    Json(#[from] serde_json::Error),
    #[error("数据库任务失败")]
    Internal,
}

pub type Result<T> = std::result::Result<T, ApiError>;

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden | Self::RoomSession | Self::RoomPermission => StatusCode::FORBIDDEN,
            Self::RoomCapacity => StatusCode::TOO_MANY_REQUESTS,
            Self::Missing => StatusCode::NOT_FOUND,
            Self::Bad(_) | Self::LegacySnapshotUnsupported => StatusCode::BAD_REQUEST,
            Self::Conflict | Self::ConflictMsg(_) => StatusCode::CONFLICT,
            Self::Sql(e)
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) =>
            {
                return Self::Conflict.into_response();
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = if status.is_server_error() {
            tracing::error!(error = %self, "request failed");
            "服务内部错误".to_string()
        } else {
            self.to_string()
        };
        let body = match self {
            Self::LegacySnapshotUnsupported => {
                json!({"error":message,"code":zhenxin_core::LEGACY_SNAPSHOT_UNSUPPORTED})
            }
            Self::RoomSession => json!({"error":message,"code":"ROOM_SESSION_INVALID"}),
            Self::RoomPermission => json!({"error":message,"code":"ROOM_PERMISSION_DENIED"}),
            _ => json!({"error":message}),
        };
        (status, Json(body)).into_response()
    }
}
