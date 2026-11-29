# PR：E 活动领域、作答证据与选择性遗忘

## 为什么需要这个改动

旧上下文和召回使用固定小车领域，普通故事与历史未知活动缺少可信的领域绑定。仅检查引用 ID 不能阻止摘要把“2/5，经提示改为 5/6”写成“独立答对”。旧单项遗忘还可能沿混合摘要把未选中的其他原始来源一并撤回，且未完整登记已发送模型请求读过哪些证据。

## 实际改动

- 绑定六类活动与真实实例；原话和引用回合原子保存；旧未知记录兼容；当前实例、明确祖先和获准持久偏好维持统一召回边界。
- 明确题目/作答/原答订正/转写订正，校验实际显示提示及顺序；使用同一证据图约束候选、升格、上下文、索引和家长查询。无证据的正确性或独立完成主张不能持久化。
- 实现忘摘要与撤来源两种只读预览、带摘要值确认、图变化冲突与原子回滚。A→x、B→x+y、C→y 中撤 x 保留 y/C，忘 A 保留 B/C；只有显式派生边继续传播。
- 实际词法/语义/回退模型路径在调用前登记最终输入，针对已读取受撤材料的在途请求和输出清理；保留独立用户输入和无关请求。
- 提供 Workstation 身份校验和取消接线、PM 最小路由 patch、C 精确手动播放 patch，以及 F 固定候选验收清单。

## 依赖、版本和文件归属

Base：`300de384424175f809d2a4b5b2679971e5176342`。Head 分支：`work/e-learning-memory`。最终源码提交：`83410438f0032938f6fb31748fe4fe2aedde29f5`；后续文档提交无源码差异。

目标：`integration/companion-next`。截至本轮检查目标分支不存在；依据任务包 07，先发布任务分支和 compare，待 PM 建立目标后创建 draft PR，不改投 main。本文可直接用作 PR 描述。

语义使用 PM 决策 v0.1。C2 契约提案提交 `41f455fd884dc86cc85b340d51aac641bf9da8dc`，作答/遗忘提案提交 `5bcb85e0509ee22db3224d1544996660dd789e38`；新增 wire 为待 PM 冻结的 v1 提案。

仅修改 E 的 Store/迁移、教学和记忆语义、工作台活动模块及业务测试/交接文档。未改 PM 路由总接线、D UI、C 模型/音频进程或 F manifests/lock。两份 patch 仅位于文档中。

## 验证

| 层级 | 命令 | 实测结果 |
|---|---|---|
| 生产库 | `cargo test --locked --offline -p ai-tutor --lib -- --test-threads=4 --skip vision::tests::native_face_model_contract_and_blank_inference` | 711 passed，0 failed，6 ignored，1 filtered |
| 原始集成源文件 | `python rust/ai-tutor/tests/run_activity_domain_tests.py` | 16 目标，128 passed，0 failed，0 ignored |
| 针对性依赖回归 | `python rust/ai-tutor/tests/run_activity_domain_tests.py request_context selective_forget` | 5+13 passed |
| patch | 分别 `git apply --check` 两份交接 patch | PASS；未代替 owner 应用后编译 |
| 原 Linux 集成命令 | `cargo test --locked --offline -p ai-tutor --test activity_continuation --test education_provenance --test product_workflow` | FAIL_BUILD：自动编译 Windows 专用 ptz-read-probe，未执行测试断言 |

实测为 Linux、Rust/Cargo 1.100.1、临时真实 SQLite 和生产库；涉及外部模型的输入/传输/向量为合成或记录式测试边界。没有真实模型质量、浏览器可见性、Windows 包和设备验收。执行器直接引用原测试源与真实库，保持依赖版本/来源/checksum，不改产品 Cargo 文件。

## 剩余事项与验收

PM：建立指定目标分支，冻结新增字段，应用路由/409 映射，与 D 同版禁用旧单项 DELETE。
D：活动/确认输入、显式作答、历史详情及预览确认 UI；用真正发布资产验证可见/离屏/后台回执。
C：应用精确手动播放退休 hook，区分发出取消、任务退出、逻辑音频代次和设备排空；不影响替代播放。
F：门控 Linux 的 Windows bin，固定候选与产物，集中执行 12 条已通过软件场景及 7 条未运行产品联测。Windows、固定模型、凭证、权重和设备缺项只影响相应验收。

旧请求没有最终上下文收据时不补造历史输入；遗忘指纹不声称能识别全部同义改写。产品入口未接入项为 READY_INTERFACE。

完整记录：`docs/workstreams/e_learning_memory.md`、`e_validation_results_v1.json`、`e_central_acceptance_v1.md`、`e_evidence_wiring_v1.md`。
