# 共享错误与回复

WuwaNN 的共享入口是插件内部的 `src/utils/error_reply.rs`。沿用参考 Python 的 `ErrorCode`、`error_reply` 命名；业务模块统一使用这里的错误类型与回复助手。

## 通用提示

`ErrorCode` 表示可展示的业务类别，`ReplyError` 将它放入 `anyhow::Error`。`error_reply(code, prefix)` 生成含错误代码和操作提示的文字；`code.error()` 则保留类型，供统一回复出口识别。

| 类别 | 代码 | 用途 |
| --- | --- | --- |
| `RoleUnavailable` | -100 | 未查询到鸣潮角色 |
| `CredentialExpired` | -101 | 登录凭据已失效的展示提示 |
| `LoginRequired` | -102 | 需要登录或关联登录账号 |
| `BindingRequired` | -103 | 需要绑定 UID |
| `ProfileNotPublic` | -106 | 我的资料未对外展示 |
| `CharactersNotPublic` | -107 | 共鸣者列表未对外展示 |
| `RetryLater` | -990 | 账号信息或服务正在更新 |
| `AccessLimited` | -998 | 库街区限制访问 |
| `Unexpected` | -999 | 通用未完成提示 |

```rust
use crate::utils::error_reply::ErrorCode;

// 业务判断返回有类型的错误，交给命令出口生成最终文字。
return Err(ErrorCode::BindingRequired.error());
```

已明确需要一段展示文字时，也可直接生成：

```rust
use crate::utils::error_reply::{ErrorCode, error_reply};

let text = error_reply(ErrorCode::LoginRequired, event.command_prefix());
```

命令回复应传 `event.command_prefix()`，使登录等操作提示使用本次命令的有效前缀。空白或无效前缀由共享模块回退为 `ww`；不要在通用提示中自行拼接固定 `ww登录`。

## 自定义业务文案

`UserError(pub String)` 与 `user_error(message)` 用于已明确可以展示给用户的业务文案。需要静态字符串兼容时使用 `StaticUserError`。各功能的 `EchoUserError`、`WikiUserError`、`PeriodUserError` 等名称是共享类型的兼容重导出，原有构造方式与公开路径仍可使用。

```rust
use crate::utils::error_reply::user_error;

if !(1..=128).contains(&page) {
    return Err(user_error("页码必须在 1–128 之间"));
}
```

这些类型中的文字会成为公开回复。使用明确的业务说明与允许展示的参数；不要把任意上游错误、请求 URL、响应体、SQL、token、DID 或请求头转成 `UserError`。

局部纯输入与操作校验也可用三个插件内部 marker 宏：`user_anyhow!` 构造公开业务错误，`user_bail!` 提前返回，`user_ensure!` 在校验不成立时返回。它们支持格式化文案，并可在只有本地校验的模块中保留原宏名称：

```rust
use anyhow::Result;
use crate::utils::error_reply::{
    user_anyhow as anyhow, user_bail as bail, user_ensure as ensure,
};

fn parse_page(value: &str) -> Result<usize> {
    ensure!(value.len() <= 32, "页码参数过长");
    let page = value.parse::<usize>()
        .map_err(|_| anyhow!("页码必须是整数"))?;
    if !(1..=128).contains(&page) {
        bail!("页码 {page} 超出 1–128 范围");
    }
    Ok(page)
}
```

这些宏只标记本地已确定可公开的校验文案。远程调用、文件、数据库或凭据错误应保留原类型并用 `?` 传播，不要通过 marker 宏包裹 `error`、`error.to_string()` 或任意响应内容。包含技术错误构造的模块应逐处显式使用 marker，避免统一替换宏导入后把技术错误误标为公开。

## 统一回复出口

`reply_text_with_prefix(error, prefix, fallback)` 优先识别公开错误，其他错误只返回调用方提供的安全 `fallback`。命令处理器通常这样使用：

```rust
use crate::utils::error_reply::reply_text_with_prefix;

let text = reply_text_with_prefix(
    &error,
    event.command_prefix(),
    "查询未完成，请稍后重试。",
);
bot.send(text).await?;
```

没有命令上下文的工具或汇总结果可用 `reply_text(error, fallback)`，默认前缀为 `ww`。需要在未知错误时保留原有日志或分支时，用 `public_error_message_with_prefix(error, prefix)`；它返回 `Option<String>`，未识别时由调用方选择固定文案。`public_error_message(error)` 是默认前缀版本。

助手沿错误原因链识别 `ReplyError`、`UserError`、`StaticUserError`，并保留已有缓存目标及库洛限流、凭据失效错误的公开提示。分页、发送证明、凭据撤销等专门业务流程继续保留自己的类型和处理契约。

`anyhow::Context` 不会丢失内层公开错误，技术上下文不会拼入回复：

```rust
use anyhow::Context;
use crate::utils::error_reply::{reply_text, user_error};

let result: anyhow::Result<()> = Err(user_error("页码无效"));
let error = result.context("读取公开内容分页失败").unwrap_err();
assert_eq!(reply_text(&error, "查询未完成"), "页码无效");
```

因此不要用 `bot.send(format!("查询失败：{error}"))` 或 `error.to_string()` 作为任意技术错误的聊天出口。未知错误的 `fallback` 应说明本次操作是否已确认完成及用户可以采取的下一步，不声称未验证的回滚、提交或凭据失效。

## 展示类别与凭据证据

`ErrorCode::CredentialExpired` 只是展示类别。构造 `ErrorCode::CredentialExpired.error()` 不会产生真实的 `KuroCredentialExpired`，也不能替代它作为标记失效、撤销关联或清理凭据的证据。

真实失效证据来自库洛集成层对账号角色列表响应的明确判定，继续遵循 [凭据管理](CREDENTIAL_MANAGEMENT.md) 的代码 220、所属关系、凭据引用和修订校验。超时、网络错误、限流、BAT 失效以及选择某个展示代码，都不能证明登录 token 已失效。回复可以归一化，原始专门错误类型与撤销证据必须保持。

## 独立验证

在框架根目录运行错误回复与当前会话登录测试：

```bash
NUONO_TEST_DATABASE_BACKEND=sqlite cargo test --manifest-path plugins/wuwann/Cargo.toml --test error_replies --test login_destination -- --include-ignored
NUONO_TEST_DATABASE_BACKEND=postgres cargo test --manifest-path plugins/wuwann/Cargo.toml --test login_destination -- --ignored
```

登录测试创建隔离数据库，检查六种平台会话的票据、发送目标和原生提及，结束后清理测试库。PostgreSQL 命令需要本地测试管理库；这些集成测试不依赖旧业务测试素材，也不会请求真实库街区服务。
