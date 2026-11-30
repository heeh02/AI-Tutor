# D12 学习与遗忘联合候选复现

下面的两组命令分别组装 **D+C 题目录音**、**D+E 提交恢复**。每组在自己的临时检出中编译前端和后端，由同一份正式 runner 启动浏览器。重跑命令固定使用 D 8a9fd4ce4ee04fe608954ace5f65e6880501f3be，两份后端均从共同基线 011ae88cba0b880bcb41c6d48bdb3986037d6953 派生。文末的实跑结果来自各自列明的历史输入，每次新组合运行另生成自己的清单和结果。

| 输入 | 固定提交 | Git tree | 采用的接口补丁 |
| --- | --- | --- | --- |
| D 产品 UI 与浏览器测试，本次重建 | 8a9fd4ce4ee04fe608954ace5f65e6880501f3be | 102d077229f9af10ce63096c5c8073881a22091a | 下列白名单导出的 D 增量 SHA-256 为 6df7c1cc6c88a681b8ebb7a60d6f2d6d1d5ef178ea95389d59feceeae78f647d |
| D 早期第二标签页测试修订 | 3cd82e889323f70893d237de227140af4af9de43 | 82853d19a01dd596e76387190be1289c55f7054e | 当时浏览器用例脚本 SHA-256 为 657dc904a137d448caf99d2e8b5e22c3b693b984ef332acbe6456ef1842d7d75，见文末历史记录 |
| C 题目录音的已发布固定点 | d3564aa04876f2581b979922819f0964d870d7d8 | 31f5ea1a43dc8b3530545784c1fc0bf960d83944 | C_V12_E_PM_VOICE_ANSWER_PROPOSED.patch，SHA-256 为 c11209dafcf9207e489b697636ac2e69415a86fc49803e9a24059ec2e87053c9 |
| E 提交和遗忘回读的本地固定点 | 3238ba7932a649cfd13d680cbf441e447baf77d9 | 85474c15407cdfea8ce78bf02f2fb5d798926cbd | e12-route-integration.patch，SHA-256 为 e9448cf3d4ff79bd2624493740970e0de93d56e8adb92b0fa356c7e1f0274145 |

核对时，E 远端 work/v1.2-e-learning-memory 指向契约提交 0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9。重跑 E 的事务需要含表中 3238ba79 固定对象的提供方检出。

运行环境需要 Cargo、wasm32-unknown-unknown 标准库、wasm-bindgen CLI 0.2.100、项目原生构建依赖、Python Playwright 和可启动的 Chromium。使用外置 Chromium 时，将 CHROME_BIN 设为可执行文件。D_REPO、C_REPO、E_REPO 可改为持有表中固定对象的其他检出，COMPANION_ASSETS 可改为已准备好的三份 F 模型资源目录。

~~~bash
set -euo pipefail
base=011ae88cba0b880bcb41c6d48bdb3986037d6953
d_rev=8a9fd4ce4ee04fe608954ace5f65e6880501f3be
d_src="${D_REPO:-/workspace/scratch/ec36e808e301/ai-tutor-d-v12}"
c_src="${C_REPO:-/workspace/scratch/1483dbc38674/ai-tutor-c-v12}"
e_src="${E_REPO:-/workspace/scratch/3cb7146fdb5b/ai-tutor-pro-e-v12}"
assets="${COMPANION_ASSETS:-$d_src/models/companion}"
out=$(mktemp -d -t d12-joint-XXXXXX)
printf 'Candidate root %s\n' "$out"

check_hash() {
  printf '%s  %s\n' "$1" "$2" | sha256sum --check --status
}

test "$(git -C "$d_src" rev-parse "$d_rev^{tree}")" = 102d077229f9af10ce63096c5c8073881a22091a
git -C "$d_src" merge-base --is-ancestor "$base" "$d_rev"
git -C "$d_src" diff --binary --full-index --no-ext-diff --no-textconv \
  --no-renames --no-color --diff-algorithm=myers --indent-heuristic \
  --unified=3 --src-prefix=a/ --dst-prefix=b/ "$base" "$d_rev" -- \
  rust/tutor-ui/src frontend/home.css frontend/layout.css \
  rust/ai-tutor/src/d12_browser_tests.rs \
  scripts/workstreams/d12-browser-cases.py \
  scripts/workstreams/d12-browser-runner-test.py \
  scripts/workstreams/d12-product-browser.py \
  docs/workstreams/patches/d12_browser_audio_fixture.patch \
  docs/workstreams/patches/d12_browser_test_registration.patch > "$out/d-ui-tests.patch"
check_hash 6df7c1cc6c88a681b8ebb7a60d6f2d6d1d5ef178ea95389d59feceeae78f647d "$out/d-ui-tests.patch"

candidate() (
  set -euo pipefail
  lane=$1
  source_repo=$2
  revision=$3
  provider_tree=$4
  route_patch=$5
  route_digest=$6
  shift 6
  dest="$out/$lane"

  git -C "$source_repo" merge-base --is-ancestor "$base" "$revision"
  git clone -q --local --no-hardlinks --no-checkout "$source_repo" "$dest"
  cd "$dest"
  git -c core.autocrlf=false checkout -q --detach "$revision"
  test "$(git rev-parse 'HEAD^{tree}')" = "$provider_tree"
  check_hash "$route_digest" "$route_patch"

  git apply --check "$out/d-ui-tests.patch"
  git apply --index "$out/d-ui-tests.patch"
  check_hash 336a73c275639b5f88172d762953fea67d8a0dcf8f191cc182908cb65c46a30f docs/workstreams/patches/d12_browser_test_registration.patch
  check_hash b1ccad625238cd3c6f4ac5c02a2353856174986db523705bbec7d799595b16d0 docs/workstreams/patches/d12_browser_audio_fixture.patch
  check_hash bf6e9f258c94a47054e36bede446f6da44b992b9a7a3d3c4ccf81d4caabbd117 scripts/workstreams/d12-browser-cases.py
  check_hash eaa69887871708f62183f0c40633871a66632c1dbe12e13874f621f9ac7104b1 scripts/workstreams/d12-product-browser.py
  check_hash 031c6a6db529333decb0fdadb9cc319506a3582991a1991606d1693d882568d0 rust/ai-tutor/src/d12_browser_tests.rs
  for patch in "$route_patch" \
      docs/workstreams/patches/d12_browser_test_registration.patch \
      docs/workstreams/patches/d12_browser_audio_fixture.patch; do
    git apply --check "$patch"
    git apply --index "$patch"
  done

  # 给独立检出的组合树一个可复算、本地使用的提交标识。
  export GIT_AUTHOR_NAME='D12 candidate build'
  export GIT_AUTHOR_EMAIL='d12-candidate@example.invalid'
  export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME"
  export GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
  GIT_AUTHOR_DATE=$(git -C "$d_src" show -s --format=%cI "$d_rev")
  export GIT_AUTHOR_DATE
  export GIT_COMMITTER_DATE="$GIT_AUTHOR_DATE"
  git -c commit.gpgSign=false commit -q \
    --no-gpg-sign -m "D12 candidate $lane with D $d_rev"
  git show -s --format='%H %T' HEAD > "$out/$lane.commit-and-tree"
  test -z "$(git status --porcelain)"

  # F build 根据 models/companion/whale-child.json 校验这三件已固定的模型资产。
  for file in whale-child.glb whale-full.png whale-lips.png; do
    install -m 0644 "$assets/$file" "models/companion/$file"
  done
  export PYTHONDONTWRITEBYTECODE=1
  export CARGO_TARGET_DIR="$out/cargo-$lane"
  python3 frontend/build.py --output frontend/dist
  python3 scripts/workstreams/d12-product-browser.py \
    --dist frontend/dist --output "$out/evidence-$lane" "$@"
)

candidate c "$c_src" d3564aa04876f2581b979922819f0964d870d7d8 \
  31f5ea1a43dc8b3530545784c1fc0bf960d83944 \
  docs/workstreams/C_V12_E_PM_VOICE_ANSWER_PROPOSED.patch \
  c11209dafcf9207e489b697636ac2e69415a86fc49803e9a24059ec2e87053c9 \
  --case question-voice

candidate e "$e_src" 3238ba7932a649cfd13d680cbf441e447baf77d9 \
  85474c15407cdfea8ce78bf02f2fb5d798926cbd \
  scripts/workstreams/e12-route-integration.patch \
  e9448cf3d4ff79bd2624493740970e0de93d56e8adb92b0fa356c7e1f0274145 \
  --case turn-recovery --case question --case forget
~~~

D 8a9fd4ce 与已验证产品源码 c6b8e856 的差异仅为浏览器用例和验收手册，产品文件逐字相同。原 c6b8e856 独立检出的正式 dist 清单 SHA-256 为 507a4ad5197ab693e04131e5bfe6faaca6e1e3f5884854791235b49d8531f75b，含 32 个文件。用该 dist 测已编译的 C 或 E 服务时，证据应记录这份 D 清单、实际浏览器用例脚本和被复用的服务端测试可执行文件。该模式下三个输入可以来自不同提交。

上面的同源重建命令会为每个组合生成新的 Git 提交与 tree、F build-manifest、后端测试可执行文件及浏览器 summary.json。组合清单的 Git 身份区别于 D 独立清单，原生测试目标重新编译；可执行文件及资产的实际 SHA-256 由本次运行记录，不能预设与复用的二进制或旧结果相同。正式 runner 比对当前源码与测试后端的 Rust 指纹，核对 dist 的 Git 状态与资源哈希，并记录检出的 UI 源码指纹。上面的命令在同一组合根目录编译并测试。现场端点是生产 Axum，测试使用临时 SQLite、脚本模型、合成 PCM 和确定性的 ASR。物理麦克风、屏幕和设备驱动须用设备验收另记。

## 能力组合

| 服务广告 | 孩子可以使用 | 提交后的核对 |
| --- | --- | --- |
| 冻结的 v1 typed | 当前题键入原答、修订和记录中实际出现的提示 | 核对本次响应，有当前来源时可读回同一条答案 |
| C 的 learning_answers.voice_input_contract 为 voice_answer_v1，且 learning_answers_v1 与 confirmed_input_v1 均可用 | 题目专属录音，核对题目及录音代次，审阅原转写，编辑后由孩子确认送往 answers | 失联后，如原标签仍有提交副本，且 current 的 latest_request_id 和答案完整证据与之吻合，可核实已接受。刷新后只有元数据或证据不全时保留未知。C 单笔使用 v1 回读边界 |
| E 的 learning_submission_v2 | 键入答案及普通输入使用 E 元数据。普通录音的已确认票据仍绑定普通输入。题目话筒在缺少 C 广告时保持不可用 | 相同所有者、nonce 与摘要可在 submissions/status 回读。遗忘另外检查 forget_confirmation_v2 |
| 同时具备 C 和 E 广告 | D 按上述来源逐笔选线，题目录音使用 C 的专属 DTO，typed 使用 E v2。普通录音和题目录音分别保留草稿，普通录音票据仅供普通输入 | C 题音这笔维持自己的 v1 确认边界。PM/C/E 联合确定服务器端 answers 分流、事务内的专属票据消费和撤回语义后，可在三方同源候选复查 |

两个 PM route patch 都修改 server.rs 的请求分派。在已组装的 C、E 两套后端上，尝试对方的 route patch 都在 server.rs 的同一处不能直接应用。E 固定候选使用原提交的 recording.rs，SHA-256 为 535b3d2d071bb696117bc64fbcf94a616525a55dbf582f3d42cacd130482eb8f。联合服务需由接口所有者整合后测试。

E 遗忘的定向刷新复测使用 c6b8e856 的正式 dist、与 8a9fd4ce 相同的浏览器脚本 bf6e9f258c94a47054e36bede446f6da44b992b9a7a3d3c4ccf81d4caabbd117，以及复用的 E 服务端测试程序 8f1ff609052ece56708e988003cadfd2f901919a76c5263a277d0df3e97c2d06。同标签刷新后进入 Records，在目标已消失的情况下按原确认只读恢复。实际查验一次，额外预览和自动重提均为零。

## 历史验收的确切输入

- C 题目录音的浏览器 PASS 使用 D f28f8ebe163267255f89e9183e18d783437a5b6f、C 本地 83d6cf1239275ec456d6ae631ffbbde6cb227bf7 及表中 c11209da… 补丁。该本地提交与已发布固定 d3564aa0… 整树相同。浏览器用例脚本 SHA-256 为 08d937ff8a0f4b7609d4cbc1027bd3647e792a22872f83cf31422a6331ba1e03。
- E 的 turn-recovery、question PASS 使用同一 D f28 脚本和表中 3238ba79… 固定后端。首次 forget 在第二标签页等待首页按钮时超时。定向复测将第二标签页直接打开其目标业务页后，forget PASS。该次测试补丁 SHA-256 为 7f52dd6d8d7098a35202e86f677b5d1b7991e7f58faec0fe0e6338e4d1ffe281，修订后脚本 SHA-256 为 657dc904a137d448caf99d2e8b5e22c3b693b984ef332acbe6456ef1842d7d75，已纳入上表的 D 3cd82e88…。
- 早期 C 9eecadad8cbcf640771100d59a582a3119ebc3f4 搭配临时补丁 02599eaf9b9183e23b8dee8689f4a9846e26677386304efc28815da7543fe852，与正式 C 补丁、录音源及回归用例均有差异。该早期组合实际编译失败（缺少 teaching_permission_status），未进入浏览器测试。后续正式组合重新编译通过，浏览器 PASS 只对应其各自实跑的 summary 和可执行文件哈希。
