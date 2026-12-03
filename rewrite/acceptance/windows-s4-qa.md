# Windows x64 独立 S4 验证记录

## 验证范围

本轮假设 Windows 候选指 FlClashX Rust 重写版；原生结果仅对应 Windows 11 x64 `10.0.26100` 的隔离 QEMU 虚机和下列实际安装载荷。

## 虚拟机替换

只删除已退出的 `login-dec03a` QEMU 副本专用差分磁盘和 UEFI 变量。该实例由本次验收创建，原进程已退出，宿主其他测试和用户进程不在删除范围内。基盘、旧证据以及 Hyper-V 实例保留。

新一轮改用微软 Windows 11 IoT Enterprise LTSC Evaluation x64 `10.0.26100.1742` 镜像和全新动态 VHDX。首次登录仅使用新镜像的专用本地测试用户；QEMU 不接入宿主网络，光盘只读，Windows 运行时写入独立差分盘。新虚机的结果不得沿用旧虚机或只读启动烟测的结论。

TCG 第一次运行超时，离线日志确认已到首次登录配置。WHPX 从同一专用差分盘继续后，访客串口确认实际进入会话 1、WebView2 安装返回 `0`，普通候选 `c81558a06627c5694fe8f62a00a769f99ad45f6b2285a979b7c8576f3efa2c33` 安装返回 `0`。访客在已安装宿主与 Core 的哈希均匹配后启动应用，观察到 PID 2104 的实际主窗口。此时只确认了安装与启动，不推断唤醒和清理。

首次安装确实完成；后续自动化在已打开的导入界面等待「导入」按钮可用时超时。离线读取 UTF-8 回执确认原始中文，未记录输入值，也未确认应用收到订阅请求，因此暂列 QA 输入工具失败，不认定为产品导入缺陷。保留日志后释放该次差分盘及专用固件变量；第二次从同一全新、只读基盘另建差分盘，改用隔离回环订阅，并显式验证 UIA 字段值及目标 PID。

第二次续跑中，实际应用 UI 打开并验证输入框值，回环上游记录到订阅请求；关机后，只读检查虚机的 `profiles.sqlite3` 确认一条订阅及合成标题 `Fresh QA Proof` 存在。之后测试在「应用配置」未出现或不可用处超时。导入已通过，应用、代理转发和 S4 尚未进入；未把超时直接判定为产品缺陷。 第二次差分盘和固件变量已在确认模拟器退出、保存回执后删除。第三版只调整探针：不翻转已启用的订阅开关，改用订阅行选择并等待实际应用结果；脚本语法和媒体哈希已核对。第三次在新差分盘上复跑，TCG 在 Windows 安装重启时正常退出，WHPX 接续后完成无人值守登录、安装、打开主窗口和回环订阅导入。探针在选择器内未匹配到配置行。只读查询实际数据库，`Fresh QA Proof` 订阅存在，`enabled_order=NULL`、保存修订为 `1`、应用修订为空、已应用来源为 `0`。这证明本轮未发起有效的选择和应用，仍不能将其判为应用配置产品故障。 第四版只改测试探针：记录选择器控件类型、可见性和开关状态，仅启用原本未启用的测试订阅。WHPX 在独立子差分盘上运行，保留尚未首登的已安装检查点；第四版随后实际运行（`-RunId native4`）并再次导入成功：UIA 看到资料库、切换订阅按钮和测试订阅的文本/按钮，但未确认选择器对话框确实打开。没有选中动作或应用请求进入数据库，仍是测试尚未完成，而不是产品应用失败。保留其 Windows 安装重启检查点，已释放第四版的可写子盘；第五版另建同级子盘（`-RunId native4 -ContinueSetup -ReplayLabel whpx-click`），用前景进程和 UIA 可点击坐标核对实际点击，并先等到对话框关闭控件。 第五版的原生运行在确认目标窗口位于前台前安全停止（`Owned application is not foreground`），未发送点击；库中仍只有一条未启用、未应用的测试订阅。已保留对照回执、移除可写子盘。第六版独立回放（`-ReplayLabel whpx-webview`）仅在无宿主网络的 QA 客户机进程中临时开启回环 WebView2 测试端口，核验监听者为待测进程的子进程，只操作可确认的目标对话框，不改变已装产品字节或宿主配置。

- 复用[验收进度表](goal-progress.md)中的安装与升级（第 7 行）、普通及 age 订阅（第 8、10 行）、S3 混合睡眠转发和退出清理（第 45 行），不视为同一个候选包全部通过。
- 本轮只验证普通本地代理的 S4 回执和复测工具，不把 S3、浏览器测试和包内容检查算作 S4 流量证据。

## bug记录

**WIN-S4-01 · P1 · 可复现，根因未确认。** 休眠恢复后普通代理无监听与实际转发。

1. 在有 S4 能力的隔离 Windows 11 x64 虚机安装普通候选，安装器 SHA-256 为 `c81558a06627c5694fe8f62a00a769f99ad45f6b2285a979b7c8576f3efa2c33`，使用不含真实凭据的合成订阅，关闭 TUN。开启连接，确认请求经 `127.0.0.1:17890` 的 HTTP CONNECT 到达受控上游并返回 HTTP 200。
2. 在虚机触发独立休眠，让 QEMU 记录 `SUSPEND_DISK` 并正常退出，再用相同的专用休眠盘启动第二个 QEMU 进程。用 Windows 事件 42、107 和 `WakeFromState=5` 核对确实从 S4 读回。不要在宿主机执行休眠、安装或接管操作。
3. **预期：** 同一个应用恢复单一 Core 所有权，仍通过代理得到 HTTP 200；正常退出后端口、路由、DNS 和系统代理回到原值。**实际：** 同一应用启动了新 Core，但 160 秒内没有代理监听或 HTTP 200，正常退出清理未验收。独立观察者在自动恢复通知后约 28.9 秒收到 WMI 进程创建报告；该差值不等于应用内部的启动计时。

原始回执位于 `D:/flclashx-rewrite-builds/windows-x64-consolidated-dec03/resume-cleanup-retry/hibernate-s4/native-s4-acceptance.json`，只读核对回执是其上一级目录的 `dsh-offline-s4-events-dec03-v2.json`。已有日志不能区分启动期限、管道连接或配置初始化失败。

**WIN-TUN-HYBRID-01 · P1 · 旧测试签名包失败，修复候选待原生复验。** Windows 11 x64 `10.0.26100` 独立 QEMU 虚机上，用包 `08141dd7e293123fe0c3003658ec05dd0e7f9b32466822107549201b7de42a41` 启用 TUN 并确认睡前代理目标返回 HTTP 200，再从混合睡眠的 S3 内存唤醒（`WakeFromState=4`）。预期继续经 Wintun 转发并在退出后清理；实际没有唤醒后 HTTP 200，清理未验收。记录见 `windows-x64-consolidated-dec03/uac150s-hybrid/native-hybrid-acceptance.json`。普通代理候选 `c81558a06627c5694fe8f62a00a769f99ad45f6b2285a979b7c8576f3efa2c33` 同类 S3 唤醒前后均 HTTP 200 且恢复网络，但不是 TUN 或独立 S4 的回归证据。

普通权限的 UAC 正向分支仍是验收缺口：包 `08141dd7e293123fe0c3003658ec05dd0e7f9b32466822107549201b7de42a41` 在交互测试显示 `permission_denied`。`uac-timing-verification/cooperative-uac-first-attempt.json` 未证明操作者明确同意，不能将其当作「同意后失败」，也不能记为通过。

## 修复内容

未修改产品运行逻辑；先收集有退出码、命名管道和应用计时的原生复现证据，再按首个失败点统一修复。

## 测试脚本

在 Windows 上用 PowerShell 7.4+ 从仓库根目录运行[自动回归入口](../scripts/test-windows-qa.ps1)。它使用 Rust 1.100.0 x64 MSVC，运行包与回执校验、宿主生命周期、Windows 电源通知与接管清理，以及桌面应用后端回归。应用后端使用测试目录和回环订阅，需实际 Core 或修改 WinINET 的用例留在隔离虚机运行。

```powershell
pwsh -NoProfile -File rewrite/scripts/test-windows-qa.ps1
pwsh -NoProfile -File rewrite/scripts/test-windows-qa.ps1 -Suite platform-windows
pwsh -NoProfile -File rewrite/scripts/test-windows-qa.ps1 -Suite app-backend
```

从仓库根目录执行。批量检查工具只读取 JSON，不会启动、关闭或连接 FlClash，也不会修改 Windows 设置。将 `SHA256` 替换为待验收安装器的实际哈希，同一命令内的回执必须属于该安装器：

```powershell
node rewrite/tools/verify-windows-s4.mjs SHA256 path/to/run-1.json path/to/run-2.json
node --test rewrite/tools/verify-windows-s4.test.mjs rewrite/tools/verify-package.test.mjs
```

退出码 `0` 表示所有回执满足检查条件，`1` 表示至少一份不完整或未通过（其余仍检查），`2` 表示调用参数不合法。工具核对回执所记录的字段，不代替原生测试或验证日志来源。

复测前先核对已准备的 QEMU 诊断副本。离线读取 `guest-stage.vhdx` 确认它以同一个安装盘为基底；宿主是带诊断的版本，Core 与原包一致。`FlClashXExactCandidateS3App` 和 `FlClashXExactCandidateS3Probe` 都使用 `InteractiveToken`，且探针任务没有触发器；启动虚机不等于探针已经开始。只读核对结果保存在 `D:/flclashx-rewrite-builds/windows-x64-consolidated-dec03/resume-cleanup-retry/dsh-s4-stage-preflight-dec03.json`。

在 Windows 宿主机上使用已准备的只读测试盘，以新的运行标识打开 QEMU 窗口。启动器只向独立差分盘和本次运行的日志写入，不连接宿主网络。

```powershell
$lab = 'D:\flclashx-rewrite-builds\windows-x64-consolidated-dec03\resume-cleanup-retry'
pwsh -NoProfile -File "$lab\dsh-start-s4-guest-dec03.ps1" -RunId s4-retest1
```

在副本中正常登录，不改变登录、UAC 或自动登录设置。将卷标为 `FLCLASH_S4_QA` 的只读光盘上的 `probe-s3.ps1` 暂存为 `C:\PackageQA\QemuS3Candidate\probe-s3.ps1`；先核对 SHA-256 为 `9d3bbb8ad5c938c6d72cbe460733fcc437aecff26bbca9138cabfd284f582075`。仅在该副本内启动已登记的任务：

```powershell
$system = Get-CimInstance Win32_ComputerSystem
if ($env:COMPUTERNAME -ne 'FLCLASHX-QA' -or $system.Manufacturer -ne 'FlClashX-QA' -or $system.Model -ne 'S3-Lab') { throw '必须在专用 QEMU 访客内执行' }
$cd = Get-Volume -FileSystemLabel 'FLCLASH_S4_QA'
if (!$cd.DriveLetter) { throw '只读探针光盘没有盘符' }
$source = Join-Path ('{0}:/' -f $cd.DriveLetter) 'probe-s3.ps1'
$target = 'C:\PackageQA\QemuS3Candidate\probe-s3.ps1'
$expected = '9d3bbb8ad5c938c6d72cbe460733fcc437aecff26bbca9138cabfd284f582075'
$previous = 'fa88d11f5d9cb7128c2b7793a62ba4871971e7bab50af4201f3e21714acd5fe4'
if ((Get-FileHash -LiteralPath $source).Hash -ine $expected -or (Get-FileHash -LiteralPath $target).Hash -notin @($previous,$expected)) { throw '探针来源或目标哈希不匹配' }
Copy-Item -LiteralPath $source -Destination $target -Force
schtasks.exe /Run /TN FlClashXExactCandidateS3Probe
```

当探针令访客休眠且第一阶段 QEMU 日志记录了 `SUSPEND_DISK` 并正常退出，才在宿主机用同一 `-RunId s4-retest1` 加 `-Resume` 启动第二阶段。收到 `observers-ready` 且 `exitObserverRegistered=true` 才计为有效重跑。对齐 `ordinary-host-trace` 中的回调、启动剩余时间和 IPC 阶段，以及 `coreStarts`、`coreStops` 的原生时间与退出码。只关闭本轮创建的虚机和进程，不按名称终止宿主上的 FlClash。

## 回归结果

在重写版目录运行 `npm run test:e2e -- --workers=1 --grep "shows a saved selection|shows the active subscription after a partial apply|imports mixed links in order"`，3 项浏览器夹具通过：保存初选、应用后清除待应用提示、部分生效保留当前配置、混合链接导入。结果不证明已安装包真正应用配置。

新虚机运行命令（`$lab` 为前文中的本机 QA 目录）：

```powershell
pwsh -NoProfile -File "$lab\dsh-deploy-fresh-winqa-dec03.ps1"
pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-dec03.ps1" -RunId native1
pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-whpx-dec03.ps1" -RunId native1 -ContinueSetup
pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-whpx-dec03.ps1" -RunId native2
pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-whpx-dec03.ps1" -RunId native2 -ContinueSetup
```

部署返回 `0`；`native1` TCG 首次启动超时，WHPX 续跑确认无人值守登录、安装和启动，通过离线 UTF-8 回执确认随后卡在导入按钮。`native2` 的首个 WHPX 冷启动返回 `1`：Windows 安装请求重启后未到首登，QEMU 报告 `failed to get xsave state`；只在同一个已关机的 QA 差分盘上继续，不把此项记为产品失败。

本轮原生复跑命令（均返回 `1`，不是产品验收通过）：

```powershell
pwsh -NoProfile -File "$lab\dsh-replay-fresh-winqa-dec03.ps1" -RunId native4
pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-whpx-dec03.ps1" -RunId native4 -ContinueSetup -ReplayLabel whpx-click
pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-whpx-dec03.ps1" -RunId native4 -ContinueSetup -ReplayLabel whpx-webview
```

三次均确认真实订阅请求和数据库持久化，三个资料库都未启用或应用。第四版未确认对话框打开，第五版前景归属核对未通过，未输入；第六版在确认 WebView2 对话框前超时，没有证明测试端点、目标对话框或选择命令发生。均未进入 Core 启动或代理验收。保留日志和 Windows 安装重启检查点，删除三个测试子盘。

- `node --test rewrite/tools/verify-windows-s4.test.mjs rewrite/tools/verify-package.test.mjs`：12 项通过（5 项新增）。
- 使用本页所列哈希和原始回执运行 `node rewrite/tools/verify-windows-s4.mjs`：返回 `1`，标出 `core-ownership`、`forwarding`、`cleanup`、`reported-error`；包身份和独立 S4 证据未被拒绝。
- 前一轮协议测试 `flutter test --no-pub test/core/protocol_contract_test.dart`：配置仓库固定版本的 LLVM MinGW 后 17 项通过。
- `cargo test --manifest-path rewrite/Cargo.toml --locked --offline -p flclash-desktop-host`：Rust 1.100.0 x64 MSVC 下，13 项宿主单元测试和 56 项生命周期测试通过，1 项仅供父测试启动的子进程夹具标为忽略。首次运行被本机 mise 的 Rust 1.99 GNU shim 拦截，改用固定工具链的实际 Cargo 和 rustc 路径后重跑通过。此套件不运行产品安装包或触发原生休眠。
- `pwsh -NoProfile -File rewrite/scripts/test-windows-qa.ps1`：默认三组全部运行，12 项包与回执、69 项宿主、17 项 Windows 平台检查共 98 项通过，1 项进程夹具忽略。单跑 `-Suite platform-windows` 也通过。平台组包含真实 Windows 通知订阅释放；代理、DNS 和 TUN 清理使用测试替身，PAC 测试只使用临时回环端口。
- `pwsh -NoProfile -File "$lab\dsh-start-s4-guest-dec03.ps1" -RunId check-dec03d -Smoke`：QEMU 报告运行中，UEFI 启动 Windows Boot Manager，模拟器退出码为 `0`。在未发生磁盘休眠的差分盘上执行 `-Resume` 返回 `1`，未启动新进程。前述结果只验证启动和保护条件，不表示 Windows 已登录或完成 S4。
- `rustup run 1.100.0-x86_64-pc-windows-msvc cargo test --manifest-path rewrite/Cargo.toml --locked --offline -p flclash-core-adapter --test apply_transaction`：8 项通过。测试通过内存 RPC 和替身验证配置应用、更新失败保留旧配置、冲突保护和关闭请求应答，不代替真实订阅导入或原生 S4。

### 不经过睡眠的已安装版真实代理与退出

执行 `pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-split-dec03.ps1" -Mode exit -RunId native4 -ContinueSetup -ReplayLabel whpx-exit1`，返回 `0`。原版安装包 `c81558a0…`、已装宿主 `722bba88…` 和 Core `058a69d4…` 均通过字节哈希核对。仅在客户机中用合成普通配置自动连接，不启用 TUN / 系统代理，不触发睡眠。两次真实 HTTP CONNECT 均返回 200，固定上游各命中一次；宿主/Core 依次为 6520/9376 与 9608/9656。同一被测进程通过正常窗口关闭（关闭保留后台设为关）退出码 0；每次确认宿主、Core、Helper 无残留、17890 端口释放，DNS、路由与 WinINET 所查字段等于基线，首次退出后重新启动及转发正常。不是 UI 应用配置、TUN、系统代理接管或唤醒后清理证据。可写子盘已删除，原始回执保留。 已复核保留的 `native-fresh-exit-verified` 目录内原始回执、安装包和访客探针的 SHA-256。

平台对照命令 `pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-split-dec03.ps1" -Mode platform-power -RunId native4 -ContinueSetup -ReplayLabel whpx-platform-power1` 返回 `64`：PowerShell 启动时找不到脚本，未创建虚机。随后用 OPS 核对：平台 ISO、启动脚本、以前的 `qemu-img.exe` 和空白 UEFI 变量模板已不在原路径，独立基础 VHDX、已准备校验点、退出回执和原始安装器仍在。不覆盖已清理的文件，不把此项计作 Windows 原生 S4 失败。下步在独立的 QA 目录重新准备最小启动介质和 QEMU 工具。

后续曾在私有 `control-v1` 目录用已封存退出介质重建 Windows-only 镜像（`python $scratch/repack-platform.py $retainedExitIso` 返回 `0`，生成 SHA-256 `13702c9d2f2c06070c2748e26308402551a5bbc316532ce60d8ce70bec46915c`），并通过 Windows PowerShell 语法解析。独立的 `python $scratch/qmp-capabilities.py $qemu` 仅查询无磁盘 QMP，返回 `0`，确认缓解缺少 `qemu-img.exe` 所需的 `blockdev-create` 及 QCOW2 backing 选项。启动前复核发现原新建 Windows 临时目录整体已不存在，连同基盘、启动检查点和新生成的介质均无法读取；在 QA 保留目录内未找到迁移副本。不重新采用旧访客磁盘，不报告本轮执行了原生休眠。保留的原版正常退出回执 SHA-256 `7b6b0d862f3a293f8d5d4c06b164b44122b91b66d9c184f001663567e129243f` 不变。

### 独立 S4 诊断回放

使用全新评估版 Windows 安装重启检查点，另起子盘并运行 `pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-s4-trace-dec03.ps1" -RunId native4 -ContinueSetup -ReplayLabel whpx-s4trace1`。只读介质 SHA-256 `2d084fcb28ecbf2789ac2d9dfaf121bc35d2b27718a47fdeeba42c381c4bdf64`。本次只有诊断宿主换为 `434cf72f…`，Core 和安装包字节未改；合成首次启动配置仅自己的客户机有，不计作 UI 应用配置通过。

已实际观察到冷启动时诊断宿主 PID 3020 创建 Core 6940，命名管道对端识别和 `initClash` 应答成功。对 Core 自己的监听执行 HTTP CONNECT，收到固定的 HTTP 200 响应并有回环上游一次命中。随后访客已发出 `requesting-s4`。只读 Windows 事件日志显示 Kernel-Power 42，`TargetState=5`、`EffectiveState=5`；WHPX 只记录 `SHUTDOWN/guest-shutdown`，未产生 `SUSPEND_DISK`，也未启动恢复阶段或记录 107。该次命令返回 `1`，只证明休眠前转发及系统请求进入 S4，不是唤醒后产品失败。回执保留后移除该可写子盘，另起 TCG 同级子盘进行单变量对照：`pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-s4-trace-dec03.ps1" -RunId native4 -ContinueSetup -Accelerator tcg -ReplayLabel tcg-s4trace1`。

TCG 对照中，诊断宿主 PID 924/Core 2808 也经 HTTP CONNECT 返回 200，固定上游恰好命中一次。`shutdown.exe /h` 后 QEMU 同样只记录访客关机，未出现 `SUSPEND_DISK` 或第二阶段；离线检查 `hiberfil.sys` 存在但签名为空，未把它当作可恢复磁盘。已保留回执并删除可写子盘。下一项改用与原证据相同的异步 Win32 `SetSuspendState(true,false,false)` 并明确启用完整休眠映像；不动产品。介质 SHA-256 `d0acd2be281bb64f56997456c44ff8d962bc21e6ff9f12dbdbf7e8cd02280051`，独立命令为 `pwsh -NoProfile -File "$lab\dsh-run-fresh-winqa-s4-trace-dec03.ps1" -RunId native4 -ContinueSetup -ReplayLabel whpx-s4trace2`。

Win32 直调对照也实际返回 `1`：PID 8796/Core 9120 冷启动 HTTP 200，Windows 记录事件 42（目标和有效状态均 5），但 QEMU 仍只记录访客关机；完整休眠文件为 4,288,323,584 字节，文件头为空，没有可恢复映像、恢复阶段或 107。新客户机的环节尚未到唤醒，不否定旧候选的既有唤醒后断流证据，也不能用于调整产品超时。下步先做不启动 FlClashX 的 Windows S4 平台对照，确认新镜像的休眠策略及写盘事件；产品 S4 与普通代理退出清理分别评估，不再串为同一个前置条件。

使用已装普通候选做独立退出对照。全新 Windows 11 `10.0.26100.0` 和 WebView2 中，安装器 `c81558a06627c5694fe8f62a00a769f99ad45f6b2285a979b7c8576f3efa2c33` 返回 0。用合成配置连续两轮从主窗口启动并经本地 HTTP CONNECT 收到受控上游 HTTP 200。正常关闭主窗口后，两轮的应用和 Core 均退出，监听释放，路由、DNS 和 WinINET 与测试前一致。该运行未请求休眠，未启用 TUN 或系统代理。可复核回执 `resume-cleanup-retry/native-fresh-exit-verified/native-clean-exit-fresh-win11.json` 与原始串口一致，安装器从只读测试介质恢复并校验了 SHA-256。

原诊断副本的 Windows 测试盘仍可只读挂载，已核对诊断宿主、实际 Core 和探针哈希。当前原测试账号凭据、QEMU `qemu-img.exe` 和原固件变量模板均已缺失，重放未进入 Windows，也未产生新的 S4 结论。后续需在具备受控登录和磁盘工具的隔离客户机补齐该诊断。

恢复尝试中，三个已关闭的 Hyper-V 验收实例均缺少登记的 VHDX。下载新 Windows 安装介质和虚拟机工具的命令被执行环境策略拦截。续跑核对到 `D:/FlClashX-Isolated-Windows-QA/dec03-platform-v1/windows-ltsc-eval-x64.iso` 只有 4,780,032 字节，且与固定的官方镜像 SHA-256 不符。下一次原生复测需要可登录的专用 Windows 11 虚机或完整系统安装介质。

## 仍存在的风险

- 实际运行 `pwsh -NoProfile -File "$lab\dsh-start-s4-guest-dec03.ps1" -RunId login-dec03a -WindowSeconds 300`：QEMU 交接到 Windows Boot Manager；五分钟内未获得启动探针的 `observers-ready` 或 `SUSPEND_DISK`，然后仅通过 QMP 正常关闭本轮创建的访客。`dsh-s4-run-login-dec03a/run-1df49646.json` 记录 `windowExpired=true`、`sleepEvents=0`。宿主上原有 FlClash 的进程 ID 不变。模拟器退出码 `0` 不代表 S4 成功。
- 独立 S4 尚无通过的原生回执。已核对诊断宿主 `434cf72f…` 与未修改 Core `058a69d4…`。下一次从保留的全新 Windows 安装检查点另起子盘，单独做 S4 生命周期诊断，不继续把它串在订阅选择器探针之后。诊断用已知、合成的普通代理配置；先验证实际冷启动的主机阶段记录与转发，再分别对齐独立唤醒回调、Core 创建/退出、命名管道对端验明及初始化应答。现有诊断包不会独立记录配置激活/监听 RPC；若首次停在这些阶段，再只补对应边界。普通代理不经过 TUN Helper；28.888 秒是独立回调到 WMI 创建，不是主机启动预算。配置导入与选择仍需对未修改的安装包验证；诊断包仅用于定位。
- 正式签名候选、普通权限下确认 UAC 的 TUN 转发和清理，以及 ARM64 原生结果均未由本轮验证。
