# F13-06 至 F13-08 安装、恢复与 SQLite 原件复核

2026-12-01。两次 Windows 批次都从安装目录启动了固定的前版和本版。每次核对安装、卸载、数据库三个公开结果和独立的首次安装回执，并将最新批次的原始回执摘要与作业日志中的 producer 输出对齐。[3483cad 作业](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882/job/142221623886) · [ac844a9 作业](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/job/142257862330)

| Windows 批次 | 本版 Core SHA-256 | 本批重建的前版 Core SHA-256 | 数据库语义 SHA-256 |
| --- | --- | --- | --- |
| `3483cad89a921eabe0cd14d3ba0fa03877bab1a1` | `e06a3a78100bec6d96f7df51cce8dd744bcdd8868f78299fa87a349e6374466a` | `719c4b657aa9009bc71257bdcd1972379e18a6e48d2553fb982192852918553b` | `e89dd9380cb9a9b31f8b1de45759173a95ef376a29a03469a8a35927c4081404` |
| `ac844a922adc705917b078c4ddb9bbbea009fb20` | `4cfcd209411c67b1c57259dd3fd3d0b4ba173cad607f5d0c4ee3ec84025a5eea` | `2f91deb92b1d723846c089442ed76bc166c186982df7e53a85e2965122ab1dba` | `4c47cf8157d142f3a1ed6d0334e920cf77bce2a69605844b081197c592bd02d1` |

两个前版来自同一源码 `17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216`。本批重建的 manifest、build 和 Core 摘要均有变化。ac844a9 本版的 manifest/build 分别为 `0983cf86a841bcbf4730f4d22c6fbedef1fd391dc27bfc251df490062fe861fa`、`4785b992ed897bb12c6c4d9c4283db4b60fe30a54b37bb4a8f1e0f50b7537418`，配对前版为 `073f1c51068e16a996a654baceb03d3aef3987c8fce8df31b4955b7845bbe222`、`c6ed6c30eba68b4611ef7810a7a908d0095ca8818bb73da6cc58717bce4a0b5c`。两个语义摘要各自绑定当次创建的合成档案和会话。

| ac844a9 公开原件 | 已核对的实际结果 |
| --- | --- |
| [首次安装 15433600992](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15433600992) | 安装 73 个受管文件，安装根 HTTP 按字节验证 37 份 UI 资产，清理完成。执行条件为托管 Windows 构建机。 |
| [两版三案 15435326952](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15435326952) | 升级、第二目标的真实 Windows 共享锁回滚、中断恢复的 exit 均为 0。恢复案终止 5 个自有安装器，两个运行中版本替换均完成，5 个退役 UI 文件进入各自的备份。真实改坏字节触发摘要拒绝。两处磁盘空间不足来自安装器测试钩子注入。 |
| [程序卸载 15435184293](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15435184293) | 两类清单拒绝、两个中断备份、六个检查点各八项保护摘要。提交前恢复 73 件，提交后备份 73 件，重复卸载移除 0 件。运行中卸载只正常停止目标实例，另一个实例保持服务。 |
| [数据库 15434064249](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15434064249) | 三次完整安装、三次正常退出；CI 独立复核进程重开三份 SQLite 备份，确认两个档案、一个比较和两个未被接受的计划来源。 |

其中卸载私有原始回执为 101253 字节，SHA-256 为 `2113f58654f88d2ac72ed890ddecfe69b98cec68637ff2e5c43062d59778e9b4`。数据库私有原始回执为 37469 字节，SHA-256 为 `eb664cd63ad45646a48eae3a125b41653e9f8711dfef7123abe29caf99c095d4`。三案的原件长度和 SHA-256 均匹配该作业的 `CASE_PINS`。中央动作及场景各有独立的断言失败，安装结果只适用于上表的生命周期步骤。

## 暂存失败、清理归属和重放

原先的 Python 暂存复制会在文件系统满或摘要错误后留下不完整或未通过校验的文件，下一次在同一目的位置重试会被残留文件阻挡。现用排他创建打开目标，验证复制后的字节，失败时核对原父目录与该文件的系统身份，只移除本次创建的副本。安装、卸载和数据库验证器在调用子进程前记录临时目录身份并写入随机 owner 标记。清理前核对子进程退出、原目录和标记。即使同一路径的新目录带有原标记内容，观察到目录已换就保留它并报告清理未确认。

另在独占 ext4 目录中观察到删除并重建同名目录和标记时，文件系统立即复用了两个 inode。验证期间现持续持有原标记的只读句柄；POSIX 同时持有原目录句柄。清理前比对仍被持有的原对象、当前路径和标记内容，退出时关闭句柄。回归覆盖同名目录替换、彻底删除后重建、同内容标记被重建、原标记内容变化四种情况。

数据库独立复核原先先校验文件、再单独通过路径打开 SQLite。复核期间即使备份字节已变，只要所查逻辑行相同也可能通过。现在将备份复制进受控机位的新临时目录并按 producer 摘要校验，对该副本执行只读 SQLite 完整性及业务查询，复算查询过的备份摘要，再回查留存原件。慢记忆检查覆盖整个空白起步的合成数据库，包括前版创建的第二个档案。合成反例保留原逻辑行、只修改 SQLite 的 `user_version`，或仅在第二档案放入慢记忆，两者均被拒绝。

需要跨目录或跨时点复核的机位应将 `database_compatibility_smoke.py candidate --output` 指向已限权的新目录，保留 `report.json` 与 `after-{new-create,old-write,new-reopen}.{json,sqlite3}` 共七个原件，并在生产者完成时独立保存报告 SHA-256。沿用同一 `review` 入口、两个原版本签出和两包四枚原摘要，可把这七件复制到另一个受控路径复核。临时副本随复核退出清理，公开结果只包含既有计数、身份和摘要。托管执行器的公开 JSON 能交叉核验索引；重新读取已销毁机位上的 SQLite 和私有媒体需要此前留存的私有原件。[实际命令和私有文件名](F_v13_install.md)

## 本地软件实验与仍待机位的项目

```sh
python3 -B -m unittest discover -s scripts/validation -p test_release_install_smoke.py -v
python3 -B -m unittest discover -s scripts/validation -p test_release_database_compatibility.py -v
python3 -B -m unittest discover -s scripts/validation -p test_release_ci_export.py -v
```

| 组 | 本机结果 |
| --- | --- |
| 安装和暂存 | 33 项中 17 通过，16 项需要 PowerShell 或 Windows。真实 Linux 内核 ENOSPC 已执行。 |
| 数据库兼容复核 | 8 项通过，含改目录重放、第二档案的意外慢记忆和复核期间变更原件。 |
| 调用同一复制函数的 CI 导出 | 18 项中 17 通过，1 项需提供 8.3 短名的真实 Windows 卷。 |

真实空间用例在子进程私有 mount namespace 中挂载容量 1 MiB 的 tmpfs，复制 2 MiB 普通文件。内核返回 `errno.ENOSPC`，旧安装文件保持原字节，部分目标清除后同一卷再复制成功；子进程退出后挂载消失。该项实测了 Python 安装验收及导出共用的暂存函数。Windows 安装器的真实卷空间耗尽仍需专用限额卷复验。专用虚拟机在替换和提交两点突然断电、重启后重新打开磁盘及恢复程序，仍为 `WAIT_ENV`；既有五次进程终止的记录单独保留。[来宾和宿主检查步骤](F_v13_install.md)
