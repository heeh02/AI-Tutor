# F 集中验收清单 · 活动、作答和遗忘

共同基线为 `300de384424175f809d2a4b5b2679971e5176342`，E 分支为 `work/e-learning-memory`，C2 契约提案为 `41f455fd884dc86cc85b340d51aac641bf9da8dc`。E 在流水账中按主题登记实施提交和实跑结果。F 接收 PR 分支最终 head 后固定候选，在**同一提交与发行产物**上复跑下表，把每行的 `implementation_commit` 填为本次真正运行的 SHA，同时记录运行编号、命令、二进制与 UI 资产 SHA-256、操作系统、工具链和证据位置。模型、浏览器、音频使用的资源版本随对应行记录。[E 实施与验证记录](e_learning_memory.md)

### F 的复跑命令

从仓库根目录运行。原生命令用于支持产品原生依赖的平台。C2 在 Linux 实跑 `cargo test --locked --offline -p ai-tutor --test activity_continuation --test education_provenance --test product_workflow` 时构建失败（FAIL）：`ptz-read-probe` 使用了 Windows 专用 API，原命令未运行任何测试断言。Linux 替代执行器调用原集成测试文件和真实 ai-tutor 库，使用临时测试清单及锁定依赖。

```sh
cargo test --locked -p ai-tutor --lib -- --test-threads=4 --skip vision::tests::native_face_model_contract_and_blank_inference
cargo test --locked -p ai-tutor --test activity_continuation --test education_provenance --test product_workflow
cargo test --locked -p ai-tutor --test learner_answer --test selective_forget --test request_context
cargo test --locked -p ai-tutor --test scoped_semantic_context --test memory_embeddings
python rust/ai-tutor/tests/run_activity_domain_tests.py
```

复查一条用例时，在对应 `--lib` 或 `--test TARGET` 后面追加下表所列的测试名或前缀。例如 `cargo test --locked -p ai-tutor --lib real_loopback_poll_and_display_require_auth_origin_and_current_generation -- --nocapture`。带固定 ONNX 资源的 Windows 候选另跑 `cargo test --locked -p ai-tutor --lib vision::tests::native_face_model_contract_and_blank_inference -- --nocapture`。各阶段的实际结果如下。[软件实跑记录与本机工具链](e_learning_memory.md) · [Linux 执行器](../../rust/ai-tutor/tests/run_activity_domain_tests.py)

| 软件阶段 | 后端库测试 | 原始集成测试，由 Linux 执行器运行 |
|---|---|---|
| C2 活动领域 | 705 通过、0 失败、6 忽略、1 过滤 | 10 个目标、74 通过、0 失败 |
| 首个三主题检查点 | 710 通过、0 失败、6 忽略、1 过滤 | 15 个目标、123 通过、0 失败 |
| **实际模型输入依赖登记后的最终软件验证** | **711 通过、0 失败、6 忽略、1 过滤** | **16 个目标、128 通过、0 失败、0 忽略、0 过滤，退出码 0** |

新 request_context 集成夹具首轮五项均因给已归档会话写事件而失败。修正夹具的档案与活动绑定后，五项全部通过，同次 selective_forget 十三项全部通过。上表最后一行记录修复后重新运行的完整 16 个集成目标。实际旧版家长摘要和新作答依赖的计数回归也在后端库运行中通过。

### 真实软件实现与合成输入

用合成档案、临时 SQLite 和本机服务执行。表中 `--lib` 指生产库测试，斜体目标名指 `--test` 集成目标。下表 12 项软件场景均为 PASS，实施代码对应 E 分支的最终软件验证。后续 7 项产品联测目前为 NOT_RUN。F 以固定候选的实跑记录更新各行。

| case_id / owner / 本轮软件结果 | 环境与执行入口 | 输入和可观测的通过条件 |
|---|---|---|
| E-C2-01 / E / PASS | *product_workflow* · `confirmed_story_keeps_application_guidance_out_of_child_words_after_refresh` | 同一孩子选择 story，接受“让小鲸鱼去找月亮”，恢复同一会话。数据库恰有一个 learner_statement 和一个引用它的 user turn。真正的 build_context 给出 story、完整原话、独立应用引导及关闭的器材确认。此例直接调用 Store 开始和确认输入，通过现有 Axum 路由读取状态与提交交付回执。 |
| E-C2-02 / E / PASS | *activity_continuation*、*scoped_semantic_context*、*memory_embeddings* | 新开同类型 story 排除上一活动。显式续做可见受选祖先和获准的持久偏好，兄弟活动、其他档案与另一 namespace 不可见。合成向量检验候选范围，检验记录中说明是否实际调用编码器。 |
| E-C2-03 / E / PASS | *education_provenance* · `pre_domain_database_keeps_its_instances_versions_and_continuation_across_reopens`；`--lib` · `invalid_typed_starts`、`typed_start_commits_once` | 旧库连续打开两次，核对原实例 ID、事件版本、真实续做链接和旧记录。无可信类型的活动为 unknown。旧代次、档案已切换、重发时不取消新工作；并发同一开始意图仅产生一个实例。 |
| E-C2-04 / E / PASS | `--lib` · `older_asr_evidence_projects`、`complete_windows_payload_fits`；*education_provenance* · `confirmed_input_pairs_are_atomic` | 原听写与用户编辑后的文字不同，核对 Store 本地原始证据、前台上下文、后台整理输入和家长原话。在八个较新回合之后仍只向模型提供已接受文字。4,000 个引号或 emoji 的完整原话满足真实参数序列化预算。 |
| E-C2-05 / E / PASS | `--lib` · `real_loopback_poll_and_display_require_auth_origin_and_current_generation` | 真实回环 TCP 和生产路由上测试缓存状态、分句显示确认、缺认证和跨 origin 错误，随后提高代次再重发旧确认。使用合成分句与主动提交的显示回执。 |
| E-E2-01 / E / PASS | *learner_answer* · `fraction_revision_keeps_the_original`；`--lib` · `global_selection_and_the_actual_parent_digest` | “1/2 + 1/3 等于多少？”→“2/5”→明确已展示“先通分”→“5/6”。查两条真实来源、版本、活动、原话、订正和提示。未收到回执时拒绝把该提示绑定为已显示。订正 support 为 hinted，原答无期望帮助信息时为 unknown。家长 v1 按新到旧展示两条原话，保留空白。仅撤去提示后有效摘要数从 2 变为 1，两条孩子原话仍然都可见。 |
| E-E2-02 / E / PASS | *learner_answer*；`--lib` · `only_the_exact_segment_displayed_after_the_previous_answer` | 将非空“独立答对了5/6，最初也是5/6”配上合法来源/版本和原话。检查拒绝后无候选持久化，再将两条规范事实实际 stage、apply、召回并读家长投影。分段只计确已显示的指定序号，提示和答案先后次序按真实回执校验。 |
| E-E2-03 / E / PASS | *learner_answer* · `transcript_correction`、`wrong_owner_question_generation` | 语音原转写与确认文字不同，分别做“纠正转写”和“更新答案”。普通聊天仍是 learner_statement。伪造问题版本、跨档案、旧代次或事务中断时来源与作答回合均不增加。 |
| E-E3-01 / E / PASS | *selective_forget* · `forgetting_summary_follows` 和 `withdrawing_one_source` | 在两个独立 fixture 各建 A→x、B→x+y、C→y。另建引用 z 且明确依赖 A 的 D。忘 A 后 x/y/z/B/C 可查，A/D 失效；撤 x 后 y/z/C 可查，A/B/D 失效。核对实际索引和受影响后台任务。 |
| E-E3-02 / E / PASS | *selective_forget* · `stale_preview`、`explicit_replacement`、`an_applied_candidate` | 预览与提交之间新增边、变更来源版本或切换档案，旧确认被拒绝。确认成功后重试不再写；注入事务写入错误时原始图完整。重开数据库，同来源同内容的已忘摘要无法再升格为活跃记忆。独立证据支持的纠错仍可查询。 |
| E-E3-03 / E / PASS | *selective_forget* · `question_withdrawal`、`legacy_hint_without_turn_id`；`--lib` · `stale_confirmation_and_foreign_profile`、`forgetting_a_summary_preserves_a_stream` | 撤回问题或提示后，孩子的独立原话仍可核验，失效关系不能再支持教育摘要。旧状态无提示回合 ID 时只清除由已撤回回合单独支持的提示。过期确认保留 pending、任务和音频代次；成功确认对命中请求发信号，已删除流与旧显示回执不能恢复。 |
| E-E3-04 / E / PASS | `--lib` · `final_request_inputs_revoke_an_inflight_tutor_before_its_first_reply` 及 `memory_retrieval` 语义/回退用例；*request_context* 核对请求登记与依赖 | 启动真实输入 y，最终词法请求读到较早来源 x 或召回摘要 A。无助手回合时，预览仍精确列出已登记的请求。陈旧预览及错空间登记保留现有运行；撤回 x 或忘 A 使命中请求在模型发送前拒绝，y 及随后独立发起的请求保留。用临时 SQLite、真实 Workstation 准备流程、可观测的运行任务信号与合成输入。 |

### F 的产品路径验收

以下场景以仓库所列前置条件为准。F 在集成线对每行记录 `PASS`、`FAIL` 或 `NOT_RUN`；缺少依赖/环境分别填 `DEP_REQUIRED` 或 `ENV_REQUIRED`。断言失败须保留失败输出。各阶段使用不同的工具或设备时，分别保存观察记录。

| case_id / owner | 当前集中候选状态 / 条件 | 重放及判定 |
|---|---|---|
| E-HTTP-01 / PM+D+E | NOT_RUN / DEP_REQUIRED，开始及确认输入契约冻结并接入 | 运行发布页面对应的认证本机服务，使用记录请求并返回固定答案的合成模型传输；选择 story，给听写“让小鲸鱼去找太阳”，人工改为“让小鲸鱼去找月亮”后发送。核对传输收到的完整请求、一次 Store 事件与一次 user turn，切换语言/刷新活动仍相同。另测已有草稿追加、取消、切活动后迟到的录音票据及另一档案重放。 |
| E-HTTP-02 / PM+D+E | NOT_RUN / DEP_REQUIRED，显式作答、详情、双阶段遗忘和旧 DELETE 同版切换 | 从真正的鉴权 HTTP 提交 E-E2-01 案例，检查题目与来源版本、回执、家长原话和详情。在同一候选上跑 E-E3-01/02，旧单项 DELETE 无法绕开预览，过期确认提示重新预览并保留已有记录。记录实际 method/path/status 及脱敏响应。 |
| E-WEB-01 / D+F | NOT_RUN / DEP_REQUIRED，PM 路由、D 的实际发布 UI 与浏览器均具备 | 用上行合成服务启动页面。生成提示后分别折叠正文、移到视口外、将页面转入后台，查询 last_delivered_hint 和 shown_through 均保留旧值。真正可见后只确认一次。再次播放、刷新、变换 UI 语言都不会把提示写成孩子原话。记录可见元素与回执前后状态。 |
| E-VOICE-01 / C+PM+F | NOT_RUN / DEP_REQUIRED，手动播放的精确退休钩子合入，具备语音测试运行时 | 分别在已删回合播放中、另一回合替代播放中和播完后确认撤回。命中绑定的音频代次被撤销，替代播放继续。回执明确区分已发取消、逻辑代次变更、实际停止。复查旧音频完成回调与延迟 provider 返回不能恢复已撤材料。 |
| E-MODEL-01 / C+F | NOT_RUN / ENV_REQUIRED，已批准的提供方、权重与凭证 | 在固定二进制上运行 `answer-fidelity-probe --root ROOT --output NEW_DIR` 准备真实 Store 的语义样例，再用实际生成的清单摘要运行 `answer-fidelity-probe --root ROOT --prepared NEW_DIR --manifest-sha256 SHA --real-synthetic --all`。逐项核查分数、原答、提示条件及缺失信息。另用集成 story/作答页面保留同次真实请求与答复的评审记录。只准备上下文的运行写为未调用模型。 |
| E-WIN-01 / F | NOT_RUN / ENV_REQUIRED，Windows 发布机、对应发布资产和原生依赖 | 运行上方原生命令，随后用固定 `target/release/ai-tutor.exe` 及匹配 UI 运行 `python scripts/validation/release_http_smoke.py --root ROOT --ui UI --output REPORT`。记录版本、未过滤的人脸资源测试、启动与清理。HTTP 烟测与 E-HTTP-01/02 的新路由分别登记。 |
| E-DEVICE-01 / C+F | NOT_RUN / ENV_REQUIRED，仅在已获准的设备时窗执行 | 保存设备/模型版本、合成音频或获准实录、手动确认编辑及现场停止观察。真机能否听到、实际听写质量与人物是否理解分别取证；一般故事用例无需实体小车和 PTZ。 |

实际模型输出、设备听感及浏览器可见性各自留存独立证据。失败复跑复用同一 case_id、固定提交和原始合成输入。F 汇总时记录失败阶段、预期与实测值，并注明可单独执行的测试名或步骤。[活动/录音/显示接线](e_c2_wiring_v1.md) · [作答与遗忘接线](e_evidence_wiring_v1.md) · [已有模型探针](../../scripts/validation/answer_fidelity_probe.rs) · [已有发布 smoke](../../scripts/validation/release_http_smoke.py)
