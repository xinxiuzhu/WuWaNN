//! Shared user-facing errors and actionable hints for every WuWaNN feature.
//! Arbitrary transport/database error text is never a chat reply.

use std::fmt;

pub const DEFAULT_PREFIX: &str = "ww";

/// Explicitly public business text. Technical failures keep their original type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserError(pub String);

impl fmt::Display for UserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UserError {}

/// Compatibility for existing features whose messages are static literals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticUserError(pub &'static str);

impl fmt::Display for StaticUserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for StaticUserError {}

/// Local business codes corresponding to the reference plugin's shared hints.
/// They are presentation categories, never evidence for deleting credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ErrorCode {
    RoleUnavailable = -100,
    CredentialExpired = -101,
    LoginRequired = -102,
    BindingRequired = -103,
    ProfileNotPublic = -106,
    CharactersNotPublic = -107,
    RetryLater = -990,
    AccessLimited = -998,
    Unexpected = -999,
}

impl ErrorCode {
    pub fn code(self) -> i32 {
        self as i32
    }

    pub fn message(self, prefix: &str) -> String {
        let prefix = normalized_prefix(prefix);
        match self {
            Self::RoleUnavailable => {
                "库街区未查询到鸣潮角色，请确认账号已绑定角色，并检查资料的对外展示设置。".into()
            }
            Self::CredentialExpired => {
                format!("鸣潮登录已过期，请使用【{prefix}登录】重新登录。")
            }
            Self::LoginRequired => {
                format!("尚未登录或当前角色尚未关联登录账号，请使用【{prefix}登录】完成绑定。")
            }
            Self::BindingRequired => {
                format!("尚未绑定鸣潮 UID，请先使用【{prefix}登录】绑定角色。")
            }
            Self::ProfileNotPublic => "尚未开启库街区「我的资料」对外展示，请开启后重试。".into(),
            Self::CharactersNotPublic => "尚未开启库街区共鸣者列表对外展示，请开启后重试。".into(),
            Self::RetryLater => "账号信息或服务正在更新，请稍后重试。".into(),
            Self::AccessLimited => "库街区正在限制访问，请稍后再试。".into(),
            Self::Unexpected => "操作暂时未完成，请稍后重试；持续出现时请联系管理员。".into(),
        }
    }

    pub fn error(self) -> anyhow::Error {
        ReplyError(self).into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyError(pub ErrorCode);

impl fmt::Display for ReplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&error_reply(self.0, DEFAULT_PREFIX))
    }
}
impl std::error::Error for ReplyError {}

pub fn user_error(message: impl Into<String>) -> anyhow::Error {
    UserError(message.into()).into()
}

// For local input validation only; upstream errors retain their original type.
macro_rules! user_anyhow {
    ($message:literal $(,)?) => {
        $crate::utils::error_reply::user_error(format!($message))
    };
    ($format:expr, $($args:tt)+) => {
        $crate::utils::error_reply::user_error(format!($format, $($args)+))
    };
    ($message:expr $(,)?) => {
        $crate::utils::error_reply::user_error(($message).to_string())
    };
}
macro_rules! user_bail {
    ($($message:tt)+) => {
        return Err($crate::utils::error_reply::user_anyhow!($($message)+))
    };
}
macro_rules! user_ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            $crate::utils::error_reply::user_bail!($($message)+);
        }
    };
}
pub(crate) use {user_anyhow, user_bail, user_ensure};

pub fn error_reply(code: ErrorCode, prefix: &str) -> String {
    format!(
        "❌ 错误代码：{}\n📝 错误信息：{}",
        code.code(),
        code.message(prefix)
    )
}

pub fn public_error_message(error: &anyhow::Error) -> Option<String> {
    public_error_message_with_prefix(error, DEFAULT_PREFIX)
}

pub fn public_error_message_with_prefix(error: &anyhow::Error, prefix: &str) -> Option<String> {
    // anyhow also supports typed Context values, which std::error::Error::source
    // does not expose as separate causes. Explicit public context wins over its
    // underlying transport failure.
    if let Some(error) = error.downcast_ref::<UserError>() {
        return Some(error.0.clone());
    }
    if let Some(error) = error.downcast_ref::<StaticUserError>() {
        return Some(error.0.into());
    }
    if let Some(error) = error.downcast_ref::<ReplyError>() {
        return Some(error_reply(error.0, prefix));
    }
    for cause in error.chain() {
        if let Some(error) = cause.downcast_ref::<ReplyError>() {
            return Some(error_reply(error.0, prefix));
        }
        if let Some(error) = cause.downcast_ref::<UserError>() {
            return Some(error.0.clone());
        }
        if let Some(error) = cause.downcast_ref::<StaticUserError>() {
            return Some(error.0.into());
        }
        if let Some(error) = cause.downcast_ref::<super::cached_target::CachedTargetError>() {
            return Some(error.to_string());
        }
        if cause.is::<crate::integrations::kuro::KuroServiceUnavailable>() {
            return Some(cause.to_string());
        }
        if let Some(svc_err) = cause.downcast_ref::<nuono_plugin::PluginServiceError>() {
            return match svc_err {
                nuono_plugin::PluginServiceError::ServiceUnavailable { .. } => {
                    Some(crate::integrations::kuro::KuroServiceUnavailable.to_string())
                }
                nuono_plugin::PluginServiceError::Unauthorized { .. } => {
                    Some(error_reply(ErrorCode::CredentialExpired, prefix))
                }
                nuono_plugin::PluginServiceError::RateLimited { .. } => {
                    Some(error_reply(ErrorCode::AccessLimited, prefix))
                }
                nuono_plugin::PluginServiceError::Upstream {
                    code: Some(503),
                    message,
                } => Some(message.clone()),
                _ => None,
            };
        }
        if cause.is::<crate::integrations::kuro::KuroCredentialExpired>() {
            return Some(error_reply(ErrorCode::CredentialExpired, prefix));
        }
        if cause.is::<crate::integrations::kuro::KuroAccessLimited>() {
            return Some(error_reply(ErrorCode::AccessLimited, prefix));
        }
    }
    None
}

pub fn reply_text(error: &anyhow::Error, fallback: &str) -> String {
    reply_text_with_prefix(error, DEFAULT_PREFIX, fallback)
}

pub fn reply_text_with_prefix(error: &anyhow::Error, prefix: &str, fallback: &str) -> String {
    public_error_message_with_prefix(error, prefix).unwrap_or_else(|| fallback.into())
}

fn normalized_prefix(prefix: &str) -> &str {
    let prefix = prefix.trim();
    if prefix.is_empty() || prefix.len() > 128 || prefix.chars().any(char::is_control) {
        DEFAULT_PREFIX
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_hints_use_the_current_command_prefix() {
        let message =
            reply_text_with_prefix(&ErrorCode::BindingRequired.error(), "鸣潮", "fallback");
        assert!(message.contains("-103"));
        assert!(message.contains("【鸣潮登录】"));
        assert!(!message.contains("ww登录"));
        assert!(error_reply(ErrorCode::CredentialExpired, "").contains("【ww登录】"));
    }

    #[test]
    fn public_messages_survive_context_without_exposing_technical_context() {
        let error = user_error("页码必须在 1–128 之间").context("database token=private-context");
        assert_eq!(reply_text(&error, "fallback"), "页码必须在 1–128 之间");
        let error = ErrorCode::LoginRequired
            .error()
            .context("private transport diagnostics");
        assert!(reply_text(&error, "fallback").contains("-102"));
        assert!(!reply_text(&error, "fallback").contains("private"));
        let error = anyhow::anyhow!("private provider response")
            .context(UserError("公开查询未完成；没有生成残缺排行".into()));
        assert_eq!(
            reply_text(&error, "fallback"),
            "公开查询未完成；没有生成残缺排行"
        );
    }

    #[test]
    fn unrelated_errors_use_only_the_callers_safe_fallback() {
        let error = anyhow::anyhow!("token=private-cookie; SQL connection password=private");
        assert_eq!(
            reply_text(&error, "查询暂未完成，请稍后重试"),
            "查询暂未完成，请稍后重试"
        );
        assert!(public_error_message(&error).is_none());
    }

    #[tokio::test]
    async fn only_confirmed_kuro_expiry_is_credential_revocation_evidence() {
        use crate::integrations::kuro::{FixtureTransport, KuroClient, KuroCredentialExpired};

        let local = ErrorCode::CredentialExpired.error();
        assert!(local.downcast_ref::<KuroCredentialExpired>().is_none());
        let confirmed = KuroClient::new(FixtureTransport::new(r#"{"code":220}"#))
            .roles()
            .await
            .unwrap_err()
            .context("private provider diagnostics");
        assert!(confirmed.downcast_ref::<KuroCredentialExpired>().is_some());
        assert_eq!(
            reply_text_with_prefix(&confirmed, "鸣潮", "fallback"),
            error_reply(ErrorCode::CredentialExpired, "鸣潮")
        );
        let unknown = KuroClient::new(FixtureTransport::new(
            r#"{"code":500,"msg":"private upstream token=secret","data":null}"#,
        ))
        .roles()
        .await
        .unwrap_err();
        assert!(unknown.downcast_ref::<KuroCredentialExpired>().is_none());
        assert_eq!(reply_text(&unknown, "查询暂未完成"), "查询暂未完成");
    }

    #[test]
    fn local_validation_macros_keep_interpolated_actionable_text() {
        fn validate(number: usize) -> anyhow::Result<()> {
            user_ensure!(number < 3, "页码 {number} 超出范围");
            Ok(())
        }
        assert!(validate(2).is_ok());
        assert_eq!(
            reply_text(&validate(3).unwrap_err(), "fallback"),
            "页码 3 超出范围"
        );
        let usage = String::from("请提供角色名");
        assert_eq!(reply_text(&user_anyhow!(usage), "fallback"), "请提供角色名");
    }

    #[test]
    fn all_catalog_entries_have_a_code_and_actionable_message() {
        for code in [
            ErrorCode::RoleUnavailable,
            ErrorCode::CredentialExpired,
            ErrorCode::LoginRequired,
            ErrorCode::BindingRequired,
            ErrorCode::ProfileNotPublic,
            ErrorCode::CharactersNotPublic,
            ErrorCode::RetryLater,
            ErrorCode::AccessLimited,
            ErrorCode::Unexpected,
        ] {
            assert!(code.code() < 0);
            assert!(!code.message("ww").is_empty());
        }
        assert_eq!(
            public_error_message(&StaticUserError("静态公开提示").into()).as_deref(),
            Some("静态公开提示")
        );
    }
}
