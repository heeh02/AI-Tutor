# AI Tutor · Spatial Companion

一个能延续对话、记住明确偏好，并与你聊天、编故事、探索和学习的空间伙伴。日常陪伴是默认体验，教学是按需参与的活动。

当前完整对话链路运行在 **Windows 本机应用**，采用 Rust 服务、Yew 界面和 Three.js 场景，支持中英文、键盘操作与减少动态效果。PICO Space Pro 是新的主要空间客户端方向；[当前产品方向](docs/product-direction.md)定义完整头显陪伴体验的完成标准。

| 入口 | 当前实现 |
| --- | --- |
| Windows 桌面 | 对话、活动、明确偏好与来源记忆，连接本机输入和播报 |
| [浏览器 WebXR](frontend/README.md#webxr-会话回顾) | 回顾已确认回复、与角色互动、查看草稿并返回桌面继续 |
| [PICO 原生客户端](apps/pico/README.md) | Shared Space 空间容器、角色模型、头显本机录音回听；在线对话与记忆接口待接入 |

PICO 源码由固定提交导出为单应用 Gradle 根工程，供独立构建和 Vibe Lab 发行准备。真实头显显示、设备音频和平台云构建仍需验证。

## 产品体验

### 日常交流与共同活动

- 首页以机器人为中心，具有待机、聆听、思考、说话和互动动作；可一键切换小宇与鲸鱼伙伴小澜。
- 开始对话后仍停留在机器人场景，按住说话、松开转写，确认后再发送。
- 活动包括互动故事、好奇问答、创意与语言游戏、经历与感受表达。
- 首页、活动和成长记录通过底部任务栏切换，不展示模型参数或诊断后台。

### 资料与记忆

- 现有家长视角提供最近陪伴片段、原始话语和明确保存的陪伴偏好。
- 调整引导方式、阅读表达与朗读语速。
- 管理当前档案的数据与隐私；已有学习者标识保持兼容，逐步收敛到通用个人资料入口。
- 摘要 API 使用固定白名单，不向家长端投射内部目标、设备状态或技术证据。

### 学习与设备工具

独立教师工具继续提供学习者档案、模块确认、观察报告、实验、活动历史、记忆纠正和设备诊断。默认对话跟随用户当前意图，需要解释或学习时再进入相应活动。模拟数据空间与真实记录相互隔离。

## 多模态与语音

- 教学文字可使用 Kimi Code CLI 或显式配置的 DeepSeek Flash，不在请求失败后静默更换供应商。
- 本地 Whisper 负责语音识别；播报可以使用本机 Windows SAPI。
- 可选 Qwen2.5-Omni-7B-GPTQ-Int4 已完成真实文字、图片、音频输入及文字、语音输出验证。模型权重不随仓库分发，基础安装不会自动启动 Omni。
- Omni 教学请求使用完整结构化回复、Rust 校验和本地分段，不依赖不稳定的逐行 JSON 输出。
- 摄像头图片只会在用户明确点击“看看这个”时提交当前一帧；模型没有设备执行权限。
- 人脸检测只用于本地视觉互动，不识别身份，不根据表情推断用户情绪，也不以此控制设备。

## 隐私与安全边界

- 服务仅监听 `127.0.0.1`，页面与 API 使用本机认证和来源检查。
- 默认不保存原始视频、人脸裁剪或原始录音。
- 教学文字及必要上下文会发送到当前选择的远程教学服务。
- 启用 Omni 并明确提交图片时，当前画面会交给本机 Omni 服务处理；不会因此持续上传视频。
- 学习记录保存在本机 `runtime/data/`，真实与模拟档案使用独立 SQLite 数据库。
- 物理云台默认关闭。软件状态、模拟事件或设备回执不会被冒充为实体运动验收。

## 快速开始

### 环境

- Windows x64
- Rust、MSVC C++ 生成工具和 Windows SDK
- Kimi Code CLI 的正常登录，或另行配置的 DeepSeek Flash
- 麦克风、摄像头均为可选

安装与构建需要 PowerShell 和本机编译工具；运行安装后的应用不需要 Node、npm 或前端开发服务器。新机器需要检查 `.cargo/config.toml` 中的工具路径。

### 克隆

```bash
git clone https://github.com/heeh02/AI-Tutor.git
cd AI-Tutor
```

### 安装

双击 `Install AI Tutor.cmd`，或运行：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-rust.ps1
```

安装脚本会下载并校验固定版本的模型和原生依赖，构建 Rust 与 WebAssembly，暂存更新后再正常停止旧服务。失败时会恢复已替换的程序文件，不覆盖学习记录、凭证或本地策略。

源码仓库不包含模型权重、编译产物或 `bin/*.exe`，首次克隆后必须运行安装脚本。

### 启动与停止

- 双击 `Start AI Tutor.cmd` 打开经过本机认证的页面。
- 在教师工具中创建或选择匿名档案，然后回到首页开始陪伴。
- 双击 `Stop AI Tutor.cmd` 停止本机服务并释放设备；只关闭浏览器不会停止后台服务。

临时认证链接不要转发给他人。

## 构建与测试

```powershell
# 后端及集成测试
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p ai-tutor

# 界面测试
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p tutor-ui --target-dir target/ui

# Omni 本地协议测试
runtime/omni-runtime/Scripts/python.exe -m unittest discover -s scripts/omni-service -p "test_*.py" -v

# 发布界面
powershell -NoProfile -ExecutionPolicy Bypass -File frontend/build.ps1

# 独立临时目录中的安装、保留与回滚测试
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-install-rust.ps1
```

具体版本的验证结果以该提交对应的 [GitHub Actions](https://github.com/heeh02/AI-Tutor/actions) 和 PR 为准。源码与夹具检查、浏览器、真实模型和物理设备结果分别记录；历史报告通过[文档导航](docs/README.md)查询。

普通开发变更先按 [CONTRIBUTING.md](CONTRIBUTING.md) 运行相关检查。结构检查只审视本次差异，不把历史大文件当作所有新 PR 的阻碍。

## 发布限制

- 真实麦克风、实体扬声器听感、摄像头现场画质和真实触摸设备需要按现场条件单独验收。
- 物理云台跟随、急停、拔插和长期运行不属于已通过能力。
- 人脸检测第三方权重包含不同的许可元数据；商业分发前必须完成适用许可审查。详见 `models/manifest.json`。
- 当前桌面产品依赖本机服务；可部署陪伴服务与不依赖用户 PC 的 PICO 客户端按产品方向推进，不能把桌面或浏览器验证视作头显交付。
- 最终视觉验收以用户审阅实际界面为准，不以测试通过代替产品认可。

## 仓库结构

```text
rust/ai-tutor/       本机服务、教学、记忆、设备与 API
rust/tutor-ui/       Yew 界面与交互状态
frontend/            3D 场景、静态资源、样式与 WebAssembly 构建
apps/pico/           PICO 原生空间客户端；独立 Gradle 发行树由脚本生成
scripts/             安装、构建、本地服务和验证工具
models/              模型来源、版本、许可与校验清单
docs/                当前产品、架构与开发说明
tests/               跨客户端共享夹具与测试支持
runtime/             本机运行数据，不提交到 Git
archive/             已退出生产链路的参考原型
```

更多技术入口：

- [文档导航与历史资料](docs/README.md)
- [当前产品方向](docs/product-direction.md)
- [Rust 架构](docs/RUST_ARCHITECTURE.md)
- [统一陪伴智能体平台架构](docs/COMPANION_PLATFORM_ARCHITECTURE.md)
- [CLI 使用说明](docs/CLI.md)
- [后端 API 交接](docs/BACKEND_API_HANDOFF.md)

## 贡献

请从 [AGENTS.md](AGENTS.md) 和 [CONTRIBUTING.md](CONTRIBUTING.md) 开始。维护规则只有一个权威入口；进度放 PR，生成证据放 artifacts，当前说明原地更新。平台适配复用同一会话、记忆和活动协议，保留来源与贡献归属。

## 许可证

项目源码采用 [MIT 许可证](LICENSE)。第三方依赖、模型和数据集遵循各自条款；项目许可证不覆盖第三方模型或数据集的许可。

小澜使用 Manny / ningfangtianwai-pixel 发布的“小鲸鲸 · 幼年”模型，采用 CC BY 4.0。来源、修改说明与署名见 [`models/companion/ATTRIBUTION.md`](models/companion/ATTRIBUTION.md)。
