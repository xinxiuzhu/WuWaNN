use anyhow::anyhow;
use wuwann::{
    integrations::kuro::{FixtureTransport, KuroClient, KuroCredentialExpired},
    utils::error_reply::{
        ErrorCode, StaticUserError, UserError, public_error_message, reply_text,
        reply_text_with_prefix, user_error,
    },
};

#[test]
fn common_login_hints_use_the_matched_prefix() {
    for code in [
        ErrorCode::LoginRequired,
        ErrorCode::BindingRequired,
        ErrorCode::CredentialExpired,
    ] {
        let reply = reply_text_with_prefix(&code.error(), "鸣潮", "fallback");
        assert!(reply.contains(&code.code().to_string()));
        assert!(reply.contains("【鸣潮登录】"));
        assert!(!reply.contains("ww登录"));
    }
    assert!(
        reply_text_with_prefix(&ErrorCode::LoginRequired.error(), "", "fallback")
            .contains("【ww登录】")
    );
}

#[test]
fn public_business_errors_survive_context_without_showing_diagnostics() {
    let error = user_error("页码必须在 1–128 之间")
        .context("HTTP token=synthetic-secret")
        .context("database password=synthetic-secret");
    assert_eq!(reply_text(&error, "fallback"), "页码必须在 1–128 之间");
    let error = ErrorCode::BindingRequired
        .error()
        .context("private response body");
    let reply = reply_text_with_prefix(&error, "wu", "fallback");
    assert!(reply.contains("【wu登录】"));
    assert!(!reply.contains("private"));
    let error = anyhow!("private provider response")
        .context(UserError("公开查询未完成；没有生成残缺排行".into()));
    assert_eq!(
        reply_text(&error, "fallback"),
        "公开查询未完成；没有生成残缺排行"
    );
}

#[test]
fn unknown_errors_do_not_become_public_by_resembling_a_known_hint() {
    let error = anyhow!("尚未绑定鸣潮 UID; token=synthetic-private-provider-data")
        .context("http://fixture.invalid/path?secret=synthetic-secret");
    assert!(public_error_message(&error).is_none());
    assert_eq!(
        reply_text_with_prefix(&error, "wu", "查询未完成，请稍后重试。"),
        "查询未完成，请稍后重试。"
    );
}

#[tokio::test]
async fn confirmed_upstream_expiry_is_presented_without_fabricating_local_evidence() {
    let port = FixtureTransport::new(
        r#"{"code":220,"message":"synthetic-private-upstream-message","data":null}"#,
    );
    let error = KuroClient::new(port.clone()).roles().await.unwrap_err();
    assert!(error.downcast_ref::<KuroCredentialExpired>().is_some());
    assert_eq!(port.requests().len(), 1);
    assert_eq!(port.requests()[0].path, "/gamer/role/list");
    let reply = reply_text_with_prefix(&error, "鸣潮", "fallback");
    assert!(reply.contains("已失效"));
    assert!(reply.contains("【鸣潮登录】"));
    assert!(!reply.contains("synthetic-private"));

    let local = ErrorCode::CredentialExpired.error();
    assert!(local.downcast_ref::<KuroCredentialExpired>().is_none());
    assert_eq!(reply_text_with_prefix(&local, "鸣潮", "fallback"), reply);
}

#[tokio::test]
async fn unrecognized_upstream_business_text_uses_the_safe_fallback() {
    let client = KuroClient::new(FixtureTransport::new(
        r#"{"code":500,"message":"synthetic-token-and-response-data","data":null}"#,
    ));
    let error = client.roles().await.unwrap_err();
    assert!(error.downcast_ref::<KuroCredentialExpired>().is_none());
    assert!(public_error_message(&error).is_none());
    assert_eq!(
        reply_text(&error, "角色查询暂未完成。"),
        "角色查询暂未完成。"
    );
}

#[test]
fn feature_aliases_share_the_public_error_contract() {
    let errors: [anyhow::Error; 4] = [
        wuwann::wiki::service::WikiUserError("图鉴页码无效".into()).into(),
        wuwann::develop::DevelopUserError("培养参数无效".into()).into(),
        wuwann::period::model::PeriodUserError("期次无效".into()).into(),
        wuwann::rank::RankUserError("排行参数无效".into()).into(),
    ];
    for error in errors {
        let public = error.downcast_ref::<UserError>().unwrap().0.clone();
        assert_eq!(
            reply_text(&error.context("private internal details"), "fallback"),
            public
        );
    }
    let static_error: anyhow::Error = StaticUserError("公开的本地参数提示").into();
    assert_eq!(reply_text(&static_error, "fallback"), "公开的本地参数提示");
}
