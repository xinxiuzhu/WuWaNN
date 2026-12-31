# Discord 配装卡导入与声骸评分

WuwaNN 可以把官方 Discord 横版配装卡识别为核对草稿，经本人确认后保存成独立截图快照，并复用现有声骸评分内核。本批接通云端 PaddleOCR 与 OCR.space，支持中文命令、英文空格命令和中英日韩游戏名称映射。

这是截图导入，不是国际服账号登录或 UID 远端查询。换装备后需要重新上传卡片。保存截图不验证账号归属，也不会创建库街区绑定、覆盖国服面板、进入既有排行榜或触发伤害计算。

## 配置云 OCR

更新插件源码后需要重新构建、启动 Nuono 应用，才能注册新命令和密钥字段。插件稳定标识仍为 `WutheringWaves`，配置文件仍为 `data/WutheringWaves/config.toml`。也可在 Dashboard 的 WuwaNN 插件配置中编辑下面的公开参数。

| 字段 | 默认值 | 用途 |
| --- | --- | --- |
| `ocr_provider` | `paddle_jobs` | `paddle_jobs`、`paddle_sync`、`paddle_legacy` 或 `ocr_space`；按实际响应协议选择 |
| `ocr_endpoint` | 空字符串 | Jobs 默认使用 `https://paddleocr.aistudio-app.com/api/v2/ocr/jobs`，OCR.space 默认使用 `https://api.ocr.space/parse/image`；同步／旧 Paddle 服务必须填写完整接口地址 |
| `ocr_auth_scheme` | `token` | 同步／旧 Paddle 服务选择 `token`、`bearer` 或 `none`；Jobs 固定使用 Bearer |
| `ocr_model` | `PP-OCRv6` | Paddle Jobs 的模型标识；其他协议忽略 |
| `ocr_language` | `auto` | 图片识别语言：`auto`、`zh-CN`、`zh-Hant`、`en`、`ja`、`ko` |
| `ocr_space_engine` | `2` | OCR.space 引擎，允许 1–3；实际语言能力由服务决定 |
| `ocr_timeout_seconds` | `180` | 10–300 秒，包含提交和轮询的总预算 |

Paddle Jobs 示例：

```toml
ocr_provider = "paddle_jobs"
ocr_endpoint = ""
ocr_model = "PP-OCRv6"
ocr_language = "auto"
ocr_timeout_seconds = 180
```

切换到 OCR.space：

```toml
ocr_provider = "ocr_space"
ocr_endpoint = ""
ocr_language = "zh-Hant"
ocr_space_engine = 2
ocr_timeout_seconds = 180
```

凭据单独填写到 Dashboard 的插件受管密钥，不写进上述 TOML，也不发送到聊天：

| 服务 | 字段 | 宿主 canonical key |
| --- | --- | --- |
| PaddleOCR | `paddle_ocr_token` | `plugin.WutheringWaves.paddle_ocr_token` |
| OCR.space | `ocr_space_api_key` | `plugin.WutheringWaves.ocr_space_api_key` |

两套密钥可以同时保存；只使用当前选中服务的密钥。更换服务不会自动重新识别历史草稿，不会遇错后静默切换另一家服务。配置与密钥保存后，下次导入读取新值。

管理员自动化可调用 `POST /api/config/secrets`，请求为 `{"key":"plugin.WutheringWaves.paddle_ocr_token","value":"<凭据>"}`，另一项同理。沿用宿主管理认证与 CSRF 校验；服务端只允许当前已加载插件声明的密钥。`GET /api/config/secrets` 仅返回字段和 `configured` 状态，不回显值。不要把真实凭据放进示例、命令历史或版本库。

不同 Paddle 部署的响应结构确实不同：同步 `ocrResults`、Jobs 任务结果 JSONL、旧版 `text/box/confidence` 数组分别适配；OCR.space 使用带词坐标的 overlay。不能仅替换 URL 就假定协议相同。没有有效坐标或结构不匹配时导入失败，不从任意嵌套文本猜出“成功结果”。服务申请和额度以 [PaddleOCR 云服务](https://aistudio.baidu.com/paddleocr) 与 [OCR.space API 文档](https://ocr.space/ocrapi) 为准。

## 上传、核对、保存

1. 发送 `ww分析` 或 `ww analyze`，附上一张完整横版配装卡；也可先发命令，再在 60 秒内发图。不要裁掉卡片边缘。
2. 查看返回的角色、UID、武器、技能、每件声骸的主／副词条，以及声骸和套装图标候选。
3. 修正识别错误和评分必需的未知项。每次修正都会返回新的 `ID@版本`，下一条命令必须使用最新版本。
4. 显式选择服务器并确认保存。之后用快照 ID 或角色查询评分。

即时附图推荐使用 `ww分析` 或 `ww analyze`。英文 `import` 为完整单词命令，若同条消息附图，须在 `import` 后保留空格；它不会匹配 `imports`／`imported` 的前缀。

`<ID@版本>` 是回复里的草稿编号，例如 `<UUID>@1`；`<快照ID>` 是确认保存后返回的 UUID。下列尖括号是占位符，不要原样发送。

| 操作 | 中文 | 英文 |
| --- | --- | --- |
| 导入图片 | `ww分析`、`ww导入配装` | `ww analyze`、`ww import` |
| 指定图片语言 | `ww分析 lang=zh-Hant` | `ww analyze lang=en` |
| 查看草稿 | `ww配装核对 <ID@版本>` | `ww review <ID@版本>` |
| 修改一个字段 | `ww配装修正 <ID@版本> 声骸1名称 6000084` | `ww edit <ID@版本> echo1.id 6000084` |
| 确认并保存 | `ww配装确认 <ID@版本> asia` | `ww confirm <ID@版本> asia` |
| 查看草稿及快照列表 | `ww配装列表` | `ww imports` |
| 查看已保存面板 | `ww布兰特面板` | `ww brant card` |
| 查看评分 | `ww配装评分 <快照ID>` | `ww score <快照ID>` |
| 基于快照重新核对 | `ww配装复核 <快照ID>` | `ww revise <快照ID>` |
| 帮助 | `ww配装帮助` | `ww import-help` |

服务器取值为 `america`、`europe`、`asia`、`hmt`、`sea`。识别语言、聊天回复语言和服务器互相独立，程序不根据繁体中文或 UID 前缀猜服务器。

同一角色有多个账号或服务器时，可用 `ww brant card source=global server=asia uid=123456789`，或加 `snapshot=<快照UUID>`；统一面板入口会列出有歧义的范围，让本人明确选择。示例 UID 为合成数字。

已确认快照不可直接修改。`ww revise <快照ID>` 会复制它生成新的草稿，原快照保留；修正新草稿后再次选择服务器确认。新草稿的时间表示本次复核，不表示重新从游戏读取了装备。

## 修正字段

字段名称可以使用下表中文或英文。数值填 `?`、`unknown` 或 `未知` 可恢复为未知；副词条确实为空时填 `none` 或 `无`。空白图块不自动解释为无副词条。

| 中文字段 | 英文字段 | 值示例 |
| --- | --- | --- |
| `uid`、`角色`、`等级`、`链`、`角色突破` | `uid`、`character`、`level`、`chain`、`breach` | `123456789`、`Brant`／`1206`、`60`、`?` |
| `武器`、`武器等级`、`武器突破`、`谐振` | `weapon`、`weapon.level`、`weapon.breach`、`weapon.rank` | 游戏名称／ID、等级／突破／谐振数字或 `?` |
| `普攻`、`共鸣技能`、`共鸣回路`、`共鸣解放`、`变奏` | `skill.basic`、`skill.skill`、`skill.forte`、`skill.liberation`、`skill.intro` | `4` |
| `声骸1名称`、`声骸1套装`、`声骸1cost`、`声骸1等级` | `echo1.id`、`echo1.sonata`、`echo1.cost`、`echo1.level` | 名称／ID、套装名称／ID、`4`、`?` |
| `声骸1主词条`、`声骸1副词条` | `echo1.main`、`echo1.sub` | `暴击伤害=44%;攻击=150` 或 `Crit. DMG=44%;ATK=150` |

声骸编号可换成 1–5。修正词条时提交该字段完整列表，用英文或中文分号隔开；数值保留 `%`，例如固定攻击 `40` 与攻击百分比 `8.6%` 是不同词条。每件主词条需要两项，副词条最多五项。

这张样卡的实测中，Paddle Jobs 读出了角色、武器、五项技能和五槽完整主词条；OCR.space Engine 2 读出了武器、技能及前四槽副词条，角色和主词条在当前解析器下还需要手动核对。OCR.space 的逐词框混入图标误识别文字，以及部分词框跨过区域边界，都会影响拼接。这只是该样本在当前实现中的字段完整度，不代表服务的通用准确率。OCR.space 未提供识别置信度，程序保留为空。

图标相似度只是候选排序，不是正确率或已确认事实；相同／近似套装徽记可能产生错误首选，必须核对。出现多语言同名或主角多个变体时可以直接使用固定游戏 ID，不任意选第一个候选。

## 评分与现有命令

声骸评分需要角色 ID、五个槽位的声骸 ID、COST、套装 ID、两项主词条和明确的副词条列表；依赖共鸣链选择权重的角色还需要明确链数。缺项逐条列出。角色等级、突破、武器谐振、声骸等级和技能等未知项保留未知，不为了评分填成 25 级、1 谐振或技能 1 级。

未满级声骸以及明确没有副词条的声骸仍可按当前原始词条评分。使用随插件发布的内置角色权重；本批不应用全局自定义评分配置，也不计算截图的理论伤害。评分记录显示所用模板，单件按 50 分对齐，总评级固定以 250 分为基准。

面板查询统一采用“前缀＋角色＋动作”的语序，中文与英文通过角色名称和动作映射进入同一个查询操作。英文使用 `ww <角色键> card`，角色键内部不允许空格，兼容大小写，帮助示例统一小写连写：

```text
ww长离面板
ww changli card
ww xiangliyao card
```

`ww XiangliYao CARD` 与小写写法等价；`ww Xiangli Yao card` 不接受。前缀、角色键和动作之间仍用空白分隔，角色显示名仍可写成 `Xiangli Yao`。这项限制仅用于英文面板指令解析，不删除全局名称中的空格，也不改变 OCR 名称识别、核对修正或其他命令的规则。

这些指令现在共用查询入口，同时检查本人的国服绑定账号和已确认的国际服截图。国际服用户不需要国服绑定，也不需要记住 `imported`。

只有一个匹配时直接展示；多个账号、服务器、角色变体或截图来源时，先列出来源、服务器、UID、角色与截图时间，60 秒内回复编号，也可回复 `取消` / `cancel` / `キャンセル` / `취소`。选择只影响本次查询，不修改默认账号，不把截图写入国服数据。每个截图范围只列最新快照；明确指定快照 ID 可查看历史版本。

可以在同一入口显式筛选（键名使用小写）：

```text
ww长离面板 source=global server=asia uid=123456789
ww changli card source=cn uid=123456789
ww xiangliyao card source=global
ww brant card snapshot=<快照UUID>
```

超过 20 个候选时先用筛选条件缩小查询，不从截断列表自动选择。国服账号暂无缓存时显示“尚无缓存”，选中后沿用原有自动刷新配置；选择前不请求国服 API。全球截图仍以保存时的快照展示，装备变化后要重新导入。选中的绑定、快照或用户归属发生变化时要求重新查询。原有 `ww imported <角色>`／`ww配装 <角色>` 继续作为兼容入口；刷新、删除、伤害、模拟及他人公开面板等专用操作维持原有范围。

游戏名称按固定 ID 映射，中英日韩名称与繁体输入共用同一业务身份。已有中文名称和自定义别名规则保留；多语言固定名在原静态名称解析失败后、数据库别名前匹配。名称包记录固定来源版本，找不到可靠本地化名称时显示中文，不生成看似真实的翻译。聊天回复继续服从框架语言偏好，默认中文；输入英文角色名不会自动改写个人语言设置。

## 数据与验证

第 30 版迁移只新建 `ww_card_import_drafts`、`ww_card_import_snapshots`。访问要求当前完整原生用户归属；保存范围包含用户、地区、服务器、UID、角色和来源。确认要求草稿 revision 一致；并发修正拒绝旧版本，同一确认重试返回原回执，失败事务回滚。既有国服面板、绑定、凭据、排行榜及稳定标识保持原样。

库中保存结构化字段、识别证据／候选、图片摘要、来源和保存时间；上传图由所选云 OCR 服务处理。导入流程不提供整个声骸背包查询，也不证明图片上的账号属于上传者。

回归包括协议模拟响应、四语名称映射、英文面板角色键的空白边界与大小写兼容、未知值保存、跨用户／服务器／来源隔离、乐观版本和失败回滚。原始私有截图不提交仓库；真实 Paddle Jobs 返回 fixture 已替换昵称和 UID，保留实际文字坐标、置信度和其他字段。

从 Nuono 仓库根目录执行：

```bash
cargo test --manifest-path plugins/wuwann/Cargo.toml --test card_import_ocr --test card_import_scoring --locked
NUONO_TEST_DATABASE_BACKEND=sqlite cargo test --manifest-path plugins/wuwann/Cargo.toml --test card_import_storage --locked -- --ignored
NUONO_TEST_DATABASE_BACKEND=postgres cargo test --manifest-path plugins/wuwann/Cargo.toml --test card_import_storage --locked -- --ignored
```

真实卡闭环回放另用 `WUWANN_CARD_IMAGE` 指向原图，再运行 `--test card_import_live_replay -- --ignored --nocapture`，分别选择 SQLite／PostgreSQL。该测试只回放录制结果和读取本地图标，不再次调用云服务；图片摘要须匹配 fixture 清单。样卡当前需要显式核对 5 个声骸 ID、5 个套装 ID、5 个 COST 和第 5 件空副词条，共 16 项；其余已识别词条数值保持原值，核对后预期分件为 `25.51 / 32.53 / 21.54 / 26.96 / 1.00`，总分 `107.54`。这不表示所有图片都能达到同样识别完整度。

新增日语样卡已用 Paddle Jobs 实测并保留脱敏回归：清宵、雲琅、五项技能、五槽主副词条可解析；图标、COST 等未识别字段仍待核对。另一张使用拉丁字母角色名的样卡实际为德语：不把 `Wolkenglanz`、`ANG` 等字段猜成英语，未支持的武器和词条保留未知及 OCR 原文。这批仍以中英日韩四语为范围。
