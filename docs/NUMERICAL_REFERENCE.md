# 独立数值参考

参考生成器是 scripts/reference_damage_harness.py，消费者是
tests/damage_complete_reference.rs。生成器只从旧插件外层 Git 仓库读取已批准的公开对象，
以 AST 白名单编译纯定义，不导入旧包或执行初始化器，不读取用户文件、配置或凭据，不访问网络与数据库。
期望值来自原 Python 定义，不能以当前 Rust 公式或计划生成、替换。

公式提交固定为 617a28a513ab172a4d7641bfe39675b981d77105；
数值静态目录单独固定为 218ba923ac8cedd4b01de5e5037ade90b387697b。
两者分别记录 SHA。每次入口调用都使用新的合成角色 DTO 和上下文；
普通预处理调用原定义一次，武器策略明确为 Legacy，节点沿原突破假设，
零协奏沿原角色假设。输入直接对应当前 CharacterDetail 的 camelCase JSON，
测试不悄悄修改输入或切换为 Corrected。

最终集中验证时，在插件根目录执行：

~~~bash
python3 scripts/reference_damage_harness.py /path/to/outer/WutheringWavesUID \
  --output /private/tmp/wwuid-reference-calibration.json --calibrate-only
python3 scripts/reference_damage_harness.py /path/to/outer/WutheringWavesUID \
  --output /private/tmp/wwuid-reference-complete.json
WW_REFERENCE_DAMAGE_FIXTURE=/private/tmp/wwuid-reference-complete.json \
  cargo test --test damage_complete_reference --locked --offline \
  offline_reference_complete_damage_against_public_source -- --ignored --exact --nocapture
~~~

输出路径必须尚不存在。测试只读外部完整参考文件，最多 64 MiB，不编入巨型 fixture。
测试带 #[ignore]；普通回归不会自动运行。显式运行却未设置
WW_REFERENCE_DAMAGE_FIXTURE 时失败，不计为通过。
集中双库测试可显式添加 --skip offline_reference_complete_damage_against_public_source，之后具名运行本测试。

format_version=1 的产物包含 provenance、完整 entry_manifest、
四组 calibrations[*].reference、cases 和 failures。
每例保留角色输入、场景、输入 SHA、源路径/序号/标题/SHA；
result.formatted_columns 保存原始两列元组，包括 None；
captures 保留原结算方法、未取整数值、调用参数、上下文和返回完成顺序。
345 个完整基准必须与固定 AST 注册目录一致，另有六链和自定义队伍见证。
有任何生成失败或缺基准的产物不得标为完整。

消费者遍历全部校准与案例，累计全部差异后失败。数值容差为
1e-8 + |source| × 1e-11；原整数文本精确比较。
组合条目核对独立组件原值与源聚合后的两列；分段条目保留 a + b，
不虚构合计。未解锁入口必须有原 AST 早返证明，再核对所需链、
已确认链、源已知值及字面元组，不能将缺捕获填零。
源递归结算捕获会归入同一组件，不误当作新增组件。

原版有先计算普通期望、随后丢弃并返回 (None, critical) 的入口。
当前公开结果保留用户可观察的暴击值和对应策略，不暴露被丢弃的原期望中间值。
消费者将这些捕获列为 DISCARDED，核对其上下文与最终元组，
明确不宣称该被丢弃浮点已独立数值对照。只调用暴击方法的源入口也不会补造期望捕获。

验收范围是固定源码在这些合成输入下的实际用户可观察数值及结果形状；
345 个入口并不代表所有装备、技能等级、队伍状态的穷举，也不是游戏实战测量。

2026-10-06 的实际完整产物包含 345 个基础、64 个六链、2 个自定义队伍及 4 个校准场景，共 415 项。
最终消费者已全部遍历，差异为 0；完整文件 SHA-256 为
`32a78382e98bb4689990d07965b1bd7c33c5720c81c51ef7773c95dc2c7dbd27`。
修复期间参考文件、来源数据包与容差保持不变。该证据的范围仍受上文 `DISCARDED` 与非穷举说明限制。
