# 鸣潮角色练度卡批次设计

日期：2026-08-26

## 目标

在现有 Rust plugin 的登录、绑定、基础角色卡和每日便笺能力上，迁移 WWUID 的角色总览、角色数据刷新和单角色练度面板。本批必须使用真实库洛接口、类型化模型、持久化快照和 Rust 图片绘制，所有成功与失败结果均需通过聊天回复可见。

本批包含：

- 账号角色总览卡。
- 全量角色详情刷新。
- 指定角色详情刷新。
- 单角色武器、技能、共鸣链和声骸面板。
- 角色与素材图片的本地缓存和占位降级。

本批不包含：

- 养成材料与培养成本计算。
- 伤害模拟。
- 角色 PK、对比和假设替换。
- 第三方排名。

这些功能依赖独立 calculator 或第三方服务，应在后续批次单独设计和验收。

## 命令契约

插件前缀继续为 `ww`，不存在框架全局 `/` 前缀。

### 账号角色总览

- `ww卡片`
- `ww查询`

若当前用户已有默认绑定：读取该 UID 的最新角色总览与角色快照并输出长图。

若没有快照：自动执行一次全量刷新；刷新成功后出图。若有旧快照但已过期：立即用旧快照出图并标注更新时间，不因后台数据陈旧阻止查询。

总览图片包含：

- 账号角色名、UID、等级和索拉等级。
- 活跃天数、角色数、成就及库洛接口返回的探索/收集统计。
- 角色阵容网格。
- 每个角色的立绘或头像、名称、等级、稀有度、属性、武器类型、共鸣链数和当前武器。
- 数据刷新时间。

### 全量刷新

- `ww刷新面板`
- `ww更新面板`

刷新账号基础数据、角色列表和所有已拥有角色详情。输出刷新结果图，逐角色展示：

- 刷新成功。
- 刷新失败并沿用旧快照。
- 刷新失败且没有快照。
- 最后成功刷新时间。

### 指定角色刷新

- `ww刷新<角色名>面板`
- `ww更新<角色名>面板`

仅刷新匹配到的指定角色。若名称存在歧义，回复候选列表；若账号未拥有该角色，明确回复未拥有。

### 单角色面板

- `ww<角色名>面板`
- `ww<角色名>练度`

单角色面板包含：

- 角色名称、立绘、属性、稀有度、等级、突破状态。
- 共鸣链图标与解锁状态。
- 武器图标、名称、等级、突破和精炼。
- 技能图标和等级。
- 五个声骸槽位、主声骸、主副词条、套装信息和评分。
- 快照刷新时间。

图片超出平台预算时按语义区域切成最多两张，不通过整体缩小牺牲可读性。

## 业务模块

不扩张现有简化版 `RoleDetail`。新增独立业务模块和模型：

```text
integrations/kuro/progression/
  dto.rs
  client.rs
  decode.rs

wutheringwaves_roster/
  command.rs
  model.rs
  service.rs
  renderer.rs

wutheringwaves_character/
  command.rs
  model.rs
  service.rs
  refresh.rs
  renderer.rs
  names.rs

render/
  canvas.rs
  fonts.rs
  images.rs
  layout.rs

database/
  role_snapshots.rs
  roster_snapshots.rs
  asset_cache.rs
```

### KuroSessionResolver

从事件和绑定解析一次完整会话上下文：

- owner key。
- UID。
- server ID。
- 登录 token。
- DID。
- 短期 `b-at`。

后续业务服务接收会话对象，不重复查询账号、绑定和 secret。`b-at` 每次刷新重新请求，不写入业务表。

### RoleSnapshotRefreshService

负责：

- 调用刷新、角色列表、账号统计和角色详情接口。
- 受限并发刷新单角色详情。
- 先在内存中构造完整新快照。
- 成功后事务性写入。
- 部分失败时保留旧快照，并返回结构化刷新报告。

### AccountRosterService

读取账号总览和角色快照，组装稳定的 `RosterSnapshot`，供总览图片渲染器使用。若无快照则触发首次刷新。

### CharacterPanelService

解析角色名称，读取指定角色快照，组装单角色面板数据。名称匹配规则：

1. 标准名称精确匹配。
2. 常用别名精确匹配。
3. 唯一前缀匹配。
4. 多候选时回复候选列表，不自动选择。

### AssetProvider

插件包内只内置通用背景、字体、遮罩、边框和占位图。角色、武器、技能、共鸣链和声骸图片按库洛返回 URL 下载到：

```text
data/WutheringWaves/assets/
```

下载失败或文件损坏时使用占位图，不阻止整张卡生成。资产缓存记录 URL、相对路径、校验信息和更新时间。

### Render 模块

抽取角色卡、每日便笺和新面板共享的绘图原语：

- 背景 cover/crop。
- 字体加载。
- 图标缩放和 alpha overlay。
- 圆角卡片、分隔线、进度条。
- 文本截断、换行和对齐。
- 图片高度预算和语义分片。

复杂长图在受限的 blocking worker 中绘制，避免阻塞插件异步网络任务。

## 库洛接口契约

新增接口：

- `/aki/roleBox/akiBox/refreshData`
- `/aki/roleBox/akiBox/roleData`
- `/aki/roleBox/akiBox/calabashData`
- `/aki/roleBox/akiBox/getRoleDetail`
- `/aki/calculator/listRole`

继续复用：

- `/gamer/role/list`
- `/aki/roleBox/requestToken`
- `/aki/roleBox/akiBox/baseData`

每个 endpoint 必须拥有独立请求构造函数，不使用一个通用 header 模板猜测接口需求。fixture 测试必须断言：

- 完整路径。
- 每个请求头的存在或缺失。
- 完整表单字段。
- `data` 为对象与 JSON 字符串两种响应形状。

错误码需映射为可操作的业务错误：

- 登录失效。
- `b-at` 失效。
- 风险环境。
- 操作频繁。
- 参数错误。
- 网络超时与非成功 HTTP 状态。

## 类型化数据模型

Kuro wire DTO 与业务快照分离。DTO 只描述接口字段，mapper 负责转换为稳定业务模型。

### RosterSnapshot

包含：

- UID、账号名称、账号等级、索拉等级。
- 活跃天数、角色数和账号统计。
- 有序角色摘要集合。
- 刷新时间和 schema 版本。

### CharacterSnapshot

包含：

- 角色 ID、名称、稀有度、属性、武器类型。
- 等级、突破阶段和共鸣链。
- 武器快照。
- 技能快照集合。
- 声骸快照集合和套装信息。
- 原始接口更新时间、插件刷新时间和 schema 版本。

### RefreshReport

包含每个角色的刷新状态、失败原因、是否沿用旧快照和最后成功时间。命令层只消费结构化报告，不从日志字符串反推状态。

## 持久化

新增迁移：

### `ww_roster_snapshots`

- owner key。
- game UID。
- schema version。
- 类型化 JSON payload。
- refreshed_at。
- created_at / updated_at。

每个 owner + UID 保留一条最新快照。

### `ww_role_snapshots`

- owner key。
- game UID。
- role ID。
- schema version。
- 类型化 JSON payload。
- source_updated_at（若接口提供）。
- refreshed_at。
- created_at / updated_at。

每个 owner + UID + role ID 保留一条最新快照。

### `ww_asset_cache`

- asset key。
- source URL。
- 相对缓存路径。
- checksum 或 ETag（若可用）。
- updated_at。

数据库不存图片二进制。

Token、DID、短信验证码和 `b-at` 不进入这些表。

## 刷新与缓存策略

- 首次查询无快照：同步执行一次全量刷新。
- 有快照：立即出图；图片标注刷新时间。
- 显式刷新：更新全量或指定角色。
- 并发角色详情请求有固定上限，默认 2。
- 素材下载并发与角色接口并发分别限制。
- 每个刷新先完成所有可成功构造的数据，再在事务中替换对应快照。
- 单角色失败不删除旧快照。
- 全部失败且无任何旧快照时，命令才返回无法出图。

## 消息与降级行为

- 所有命令无论成功或失败都必须回复聊天。
- API 错误不得只写日志。
- 图片素材缺失使用占位图。
- 部分角色刷新失败仍生成总览和刷新结果图。
- 名称歧义回复候选列表。
- 未拥有角色明确回复。
- QQ/OneBot 走已验证的 PNG base64 图片段。
- 超长图片按模块切为最多两张。
- 其他平台先复用框架的通用图片段；适配器不支持时降级为文字摘要和更新时间。

## 测试与验收

### 接口测试

- 每个新增 endpoint 有 fixture request/response 测试。
- 断言 header 和 form 的存在与缺失，而非仅断言解析结果。
- 覆盖对象和 JSON 字符串 `data`。
- 覆盖主要库洛错误码。

### 服务测试

- 无快照首次刷新。
- 有旧快照立即出图。
- 全量刷新全部成功。
- 部分角色失败并沿用旧快照。
- 指定角色刷新。
- 名称别名、唯一前缀、歧义和未拥有角色。
- 事务写入不会因部分失败清空旧数据。

### 渲染测试

- 总览图和单角色图是有效 PNG。
- 尺寸和分片数量符合预算。
- 关键区域非空。
- 关键文本和图标存在。
- 素材下载失败时占位图仍可生成。
- 保留少量稳定参考图或区域哈希，防止布局无意退化。

### 命令测试

真实 Command 路径覆盖：

- `ww卡片`
- `ww查询`
- `ww刷新面板`
- `ww刷新千秋面板`
- `ww千秋面板`
- `ww千秋练度`

断言字符串身份和 route 保真，图片消息实际发送。

### 真实接口验收

使用数据库私有凭证运行默认忽略的集成测试：

1. 解析当前授权账号和默认 UID。
2. 请求 `b-at`。
3. 刷新账号数据。
4. 读取角色列表与账号统计。
5. 刷新至少一个单角色详情。
6. 写入快照。
7. 生成总览 PNG 和单角色 PNG。

测试只输出状态、数量、字段形状和图片尺寸，不输出凭证或完整隐私 payload。

### 完成门槛

- 插件完整测试通过。
- 插件 Clippy `-D warnings` 通过。
- Release 动态库构建通过。
- `cargo fmt --check` 和 `git diff --check` 通过。
- 真实凭证不进入源码、fixture、日志或提交。
- 四类核心命令在 QQ/OneBot 实际返回可读图片或明确错误。
