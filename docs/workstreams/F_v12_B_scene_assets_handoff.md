# B 场景发行清单交接

补丁只向 F 的 `frontend/release_assets.json` 增加四项。固定 F 父提交为 `39386e138f878b611abd3fe2cebfe5bf8e25a593`，B 父提交为 `21c7904dacbf83b1c5ec51a225b0c58b78eb5411`。独立验证合并为 `eff0748cbab42cbdd45e98d6a43ff678f38ba173`，工作树仅有清单改动。

原 B 补丁与交付补丁逐字节相同，SHA-256 为 `298cac64e8a99612302a458b7844be713ac87e32744d3f9e9b8b907556c60b8a`。已用 git 对合并前索引检查正向应用，并对改后工作树检查反向应用。清单改前 SHA-256 为 `e96fd3fd5c4522993243567240afb784261e985322014a8e6f271259b2ecb433`，改后为 `8dddc4f66fbbf2f094a9f2f1b934897cb6f9a2ad3ddff3db3b2300c073414c20`。

| 模块 | 字节数 | SHA-256 |
|---|---:|---|
| companion-scene-controller.js | 23,911 | `ec472a48deecef0965b7e772834a6e3abb3ea7fcb7ad6ba8a60146a59b53517b` |
| companion-scene-host.js | 15,782 | `84da5adf3367e8800fa0a81cf4b3074c4453a80856740d48d326c2cc0b7f9826` |
| companion-scene-pointing.js | 14,001 | `78c8b4dff8a58a4669d486959ffbef05f57f7c034b0d3b2810fc47015dd82bb5` |
| companion-scene-world.js | 20,313 | `2aec1bc42b243dcde5df44d436b14b0e6bb5f44092ee4f55e9db12a0e117aae1` |

独立重读 B 保留的 36 件真实分发试件。试件来自 B 的 `064b1ee11d9447dbdd0a209e8874a5a1d854754f`，schema 1 清单 SHA-256 为 `2f43e8ddf5e96dfce57466b2e3f3eee4bcd33ab891a66bfbd3e652334f1af2d6`，WASM 为 `12e395e50e0e4f759e0c82184e145661f573494ff769c55d361d54b4926f1876`。与上一份 B 分发试件共有的 32 件逐一相同。四个新增模块分别匹配固定 B Git 对象、合并源码和物理试件。31 件匹配合并树可读源码，三个模型与其提交内的固定哈希相符，其余两件为已构建的 JS/WASM。此处使用原试件核验字节，统一源的 v2 构建待验。

F 的 ES 解析器对全部 21 个 JavaScript 模块与 HTML 入口解析了 39 条引用边，引用目标均已登记。省去任一新模块的清单记录均被拒绝。另逐一从模块集合去掉 world、controller 或 pointing，真实解析器分别报告 scene-host 的相应依赖缺失。Node 的四组场景单测 67/67 通过，F 模块解析及闭包测试 8/8 通过。

HTML 入口沿静态边可达 15 个 JavaScript 模块。scene-host 是独立入口，world、controller 和 pointing 由它引入。B 已记录当前普通产品导航尚未挂载该场景。F393 的 WebGL 探针只为两个现有旧适配器补充带来源标记的字节收据，另要求全部发行 JS 均有收据。合并前须由 D/PM 接通面向用户的正常挂载，或由 F 将已确认的可选场景资产计入独立分发验收；单独取字节不能证明场景已显示。

PM 整合固定 B 源、F 清单及相应的 A/C/D 能力与身份契约后，还需从干净统一源生产带 v2 工具和输入证明的 Windows 候选，按该候选的新摘要执行安装、HTTP、WebGL 与中央验收。正式 F393 候选和本次 B 试件分别保留原有提交及摘要。

## 采纳顺序

负责人为 B、D 与 PM。先整合上述固定 B 源及产品挂载，再在合并树应用 `git apply docs/workstreams/patches/F_v12_B_scene_assets.patch`。F 当前分支没有这四个生产模块，不能单独把清单加入现有候选。解析验证命令为 `python -B -m unittest discover -s scripts/validation -p "test_release_module_graph.py" -v`；从统一干净源码构建正式 UI 后，继续运行 `release_portable.py --mode browser` 和固定候选中央批次。模块字节验证、单元测试与未来产品挂载各自保留证据范围。
