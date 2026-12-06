# Shell 服务就绪与启动顺序

原生 Shell 的静态服务定义位于 `resources/clarion-shell.service`。用户安装器与系统包使用
同一份定义，只替换可执行路径。服务使用 `Type=notify`、`NotifyAccess=all` 和 30 秒启动超时。
安装脚本不自动 enable、start 或 restart；切换当前桌面由部署阶段单独处理。

顺序为 `After=clarion.service graphical-session.target`，
`Before=xdg-desktop-autostart.target`，`WantedBy=graphical-session.target`。
这让合成器与 graphical target 先就绪，再允许 Shell、portal 与其他桌面服务并行启动，
Shell 保持先于应用自动启动。不要把 Shell 的 READY 反过来作为 graphical target 完成条件。

GPUI Shell 在已连接输出并绘制首帧后向本次 `NOTIFY_SOCKET` 发送 `READY=1`。
命令 socket 建立本身不代表画面已出现。`scripts/test-native-shell.py` 使用私有 datagram
socket 检查真实 READY，同时核对自有嵌套输出上的栏角色；它不连接或修改当前用户服务。

## GPUI Shell 启动阶段

时间常量集中在 `clarion-shell/src/startup.rs`，不要在各表面里复制新的毫秒数：

- `DESKTOP_BEAT`：壁纸首帧后等待 500 ms，让壁纸先可见；
- `CHROME_REVEAL`：Bar/Dock 入场动画 700 ms；
- `STARTUP_SCAN_DELAY`：桌面目录扫描在启动动画结束后开始（1200 ms）；
- `BUS_READY_WAIT`：Bar 等待托盘初始快照的上限（150 ms）；
- `DESKTOP_FALLBACK` / `CHROME_FALLBACK`：壁纸或 catalog 缺失时的有界兜底。

顺序是桌面表面/壁纸优先；壁纸首帧后发送 `DesktopAction::Ready` 并请求
`EnsureBus`；Bar 等托盘初始快照（超时回退）后出现，Dock 再等 catalog；
Dock 和 Bar 各自播放入场动画。`--no-wallpaper` 没有 DesktopView，直接由 chrome
门控创建 Bar/Dock；`--preview` 使用测试数据并跳过真实服务连接。

壁纸不再由 `DesktopView` 的 GPUI `Image` 绘制。`wallpaper_surface` 在 Shell 进程内建立
独立的 Wayland 连接，为每个输出创建一个 Background layer 的 `wl_shm` surface；
`DesktopView` 改为透明并移到 Bottom layer，只绘制桌面图标。原始 surface 首次 buffer
commit 后 `WallpaperSurface::ready` 才放行 Bar/Dock；如果没有壁纸或 surface 不可用，
有界兜底仍然生效。壁纸 buffer 提交后不再由 Shell 持有像素，静态壁纸只保留 compositor
中的一份输出尺寸 buffer。

壁纸解码和 Wayland 事件在 Shell 的单个 `clarion-wallpaper` 线程中完成；bar 顶部颜色
直接从同一份解码像素计算并回传，避免每次切换再完整解码一次。Shell 启动时把 glibc
arena 限制为 1，并在壁纸切换释放解码像素后调用 `malloc_trim(0)`，避免 glibc 的分线程
arena 把已经释放的 4K 图像长期留在 RSS 中。

`scripts/test-native-shell.py` 在 READY 后记录首帧时间、Shell PSS、线程数和线程名，
输出 `startup-metrics.json`。同一台机器上用相同 compositor、相同 renderer 分别运行
旧/新 Shell，再用 `scripts/compare-shell-startup.py old/report.json new/report.json`
比较首帧和 PSS；绝对 PSS 不是跨机器门槛。

壁纸扫描使用自己的 `wallpaper_scan_generation` 和 `wallpaper_scanning` 合并，不增加
全局配置 generation：同一时间只允许一个图库扫描，旧 generation 的批次不会写入，
壁纸目录变化或图库关闭会使旧扫描失效。全局 generation 会误取消无关任务，因此不作为
架构目标。

## 壁纸过渡

`preferences.json` 的 `wallpaper_transition` 控制首次启动和更换壁纸时的过渡，
`wallpaper_transition_duration` 控制时长（秒，0.05–5）。当前设置只暴露实际实现的
效果：`none`、`fade`、`left`、`right`、`top`、`bottom`、`wipe`、`grow`、`random`。
`simple`、`wave`、`center`、`any`、`outer` 在枚举中保留为注释项，暂不显示；以后需要
再实现。`random` 从四向/fade 中按图片选择。过渡由 `wallpaper_surface` 在输出像素上
生成帧；切换壁纸时旧图只在过渡期间保留，进度结束后立即释放。首次启动没有旧图，
过渡从黑色首帧开始，结束后只保留输出尺寸的新壁纸 buffer。

## 历史原因与验证边界

此前 GTK/Flutter Shell 的冷启动曾在同步 GTK portal 激活中等待约 25 秒。
旧服务等待 Shell READY 才完成 graphical target，而 portal 后端又等待该 target，形成运行时环。
将 Shell 放在 graphical target 之后，曾通过私有 D-Bus/嵌套 Wayland 冷启动探针和离线
`systemd-analyze verify` 验证。旧 GTK 探针耗时不代表当前 GPUI 启动性能。

新实现不再依赖 Flutter runner，但保留已验证的服务顺序。实际冷登录耗时、通知与托盘
首次出现时间仍须在正式原生版本安装后单独测量；不能从嵌套首帧推断真实开机登录时间。
