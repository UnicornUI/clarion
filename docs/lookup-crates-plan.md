# 桌面查找能力的 crate 化规划（修订版）

> 状态：核心 6 个 crate、recent-documents、desktop-launch 已落地，并进一步把 desktop-launch 并入 launcher、desktop-entry/recent-documents 并入 app-catalog（2026-12-04）；`clarion-file-search` 按规划继续留在 launcher。
> 目录布局：根目录只保留产出二进制的 `clarion`、`clarion-shell`、`clarion-settings`、
> `clarion-visual-tests`；其余库 crate 都在 `crates/` 下，下文旧路径仅作盘点历史。
>
> 第一版按「重复点」拆了 8 个 crate。这一版按**领域契约、消费场景和接口稳定性**
> 重新判断：核心收敛为 6 个 crate，应用身份并入 catalog，壁纸状态不再单独成 crate；
> Cargo features 只用于「可选的重依赖/外部集成」，不用来模拟模块级依赖。

## 0. 落地进度（2026-12-04）

已完成：

- `crates/clarion-xdg`：XDG 目录、`user-dirs.dirs` 安全解析、有界读、原子写、
  ini 编辑、`CacheEnvelope`/`SourceStamp`/`CachePolicy`；17 个测试通过。
- `crates/clarion-system-info`：合并 shell/settings 两份实现；`collect` 不启动进程，
  `collect_with_probes` 跑 `lspci`；shell 与 settings 已接入。
- `clarion-preferences::wallpaper`：`wallpaper.json` 的单一读写入口，保留未知字段；
  shell 壁纸/桌面与 settings 历史预览已接入。
- `crates/clarion-desktop-entry`：Desktop Entry 解析、desktop id、applications 扫描/查找；
  shell 的 backend、polkit、recent_documents 已改用。
- `crates/clarion-file-meta`：路径 MIME、tags、freedesktop 缩略图；shell 文件图标、
  Mime/Open With、Dock 文件夹已改用。
- `crates/clarion-theme`：GTK/KDE 主题选择与读写、`index.theme` 继承/尺寸解析、
  `IconPolicy::{Spec, Desktop}`、cursor 主题搜索与继承、主题索引缓存
  （schema/algorithm/source stamp）；launcher catalog、shell 图标解析与合成器 cursor 已接入。
- `crates/clarion-app-catalog`：从 launcher 整体搬出 catalog，含 `identity` 模块；
  shell 窗口归属匹配已改用；catalog 逐文件缓存带版本、语义输入、逐文件 stamp，
  原子写入 `$XDG_CACHE_HOME/clarion/app-catalog.json`。launcher 的 catalog re-export
  已移除，消费者直接依赖 crate。

续做完成（2026-12-04）：

- `clarion-app-catalog::identity::AppIdentity` 收编了 `recent_documents` 的强/弱身份
  启发式；`DesktopApp` 暴露 `exec` 与两个 `X-Flatpak` 字段，recent 不再重读 desktop
  文件。
- catalog 缓存从整包快照改为逐文件 `CachedEntry` + `SourceStamp`：未变化的 `.desktop`
  直接复用解析结果，变化/新增文件重读。Hidden/NoDisplay、非 Application、空 Exec
  与 OnlyShowIn/NotShowIn 等确定性结果缓存为负条目；依赖 PATH 的 Exec/TryExec 缺失
  不缓存，损坏读取每次重试。所有源文件都有条目/跳过 stamp 时直接返回整包结果，
  单文件变化才走逐文件重建。schema 升到 4。

实测（本机 158 个可见应用、约 320 个 desktop 文件，release）：无缓存全量加载
约 93–95 ms；缓存完整命中约 2.5 ms；单文件变化约 4.7 ms，全量重建约 59 ms。

图标查找优先读取各主题目录中的 GTK `icon-theme.cache`（mmap/零拷贝），并沿 `index.theme` 的继承链查找；缓存缺失、过期或损坏时回退到目录扫描，不再维护
Clarion 自己的 `current.bin` 索引。

收尾完成（2026-12-04）：

- `app-catalog::recent`：recent_documents 整体并入 app-catalog；Zed SQLite 在
  `sqlite` feature 下，shell 显式启用 `recent` + `sqlite`。
- `clarion-launcher::launch`：launch 服务并入 launcher；shell 通过 launcher 调用。
- `clarion-xdg` 接管 shell icons 的 `UserDirs`、桌面目录、clipboard/launch history
  的 state 目录。
- `AppOrder` 移到 `clarion-preferences`；移除 `preferences → launcher` 反向依赖。
- catalog 增加 `app_for_exec` 与 `DesktopApp::exec_program`，polkit 不再扫描全部
  desktop 文件；settings 的编辑器发现改用 catalog。
- `clarion-launcher::catalog` 兼容 re-export 已删除，shell 直接依赖
  `clarion-app-catalog`。
- `clarion-app-catalog` 改用 `clarion-desktop-entry::DesktopEntry`，删掉本地的
  base-group/action-group 解析、`unescape`、`string_list`、`locale_candidates` 和
  `exec_words` 副本；`clarion-desktop-launch` 的 locale/exec 解析也直接走
  `clarion-desktop-entry`。

剩余：`clarion-file-search` 按规划可能长期留在 launcher；没有新建 crate 的必要。

## 1. 判断标准

一个能力值得独立成 crate，需要同时通过三条：

1. **契约独立**：能脱离 Clarion 的 UI 描述它的职责。XDG、Desktop Entry、Icon Theme、
   MIME、Thumbnail、Linux 机器信息都有公开标准；Dock 排序、通知卡片布局、
   `desktop-positions.json` 没有。
2. **消费者有差异**：至少两个消费者，且它们的构建图或场景不同（shell / settings /
   launcher / compositor / polkit helper / 未来 CLI）。只有一个消费者、而且它已持有
   所需类型的逻辑，优先留作模块。
3. **接口是「问题」而不是「步骤」**：crate 公开的是
   「这个图标对应哪个文件」「这个窗口属于哪个应用」「这个文件用什么打开」，
   不是「先读哪个目录、再解析哪一行」。UI 策略（颜色、文案、排序、动画）不进入 crate。

如果只满足「代码写了两遍」，那是一次重构，不足以成为长期 crate 边界。

## 2. 现状盘点

### 2.1 XDG 目录与 ini 解析

| 位置 | 内容 |
| --- | --- |
| `clarion-launcher/src/catalog.rs::data_roots` | `XDG_DATA_HOME` / `XDG_DATA_DIRS`、默认值、去重 |
| `clarion-launcher/src/icons.rs::IconResolver::new` | 再写一遍 data roots，加 `~/.icons`、pixmaps |
| `clarion-shell/src/backend.rs::resolve_desktop_file` | 为 desktop id 查找再写一遍 |
| `clarion-shell/src/polkit/mod.rs::application_dirs` | 再写一遍 `applications` 目录列表 |
| `clarion-shell/src/icons.rs::theme_roots` | 只认 `~/.icons`、`~/.local/share/icons`、`/usr/share/icons` |
| `clarion-settings/src/app.rs::data_dir_roots` | 又一套 data dirs，额外处理 `themes`、`icons` |
| `src/cursor/worker.rs::ThemeSpec::new` | 又一套 `XCURSOR_PATH` / XDG / pixmaps |
| `clarion-launcher/src/usage.rs::state_root`、`clarion-shell/src/services/history.rs::state_dir` | 各自解析 `XDG_STATE_HOME` |
| `clarion-shell/src/icons.rs::user_dirs`、`clarion-shell/src/desktop.rs::desktop_directory` | 两套 `user-dirs.dirs` 解析 |

这不仅是重复，也是**规则漂移**：是否过滤相对路径、是否读 KDE 配置、是否认
`XDG_DATA_DIRS`，各处并不一致。

### 2.2 Desktop Entry 解析

| 位置 | 内容 |
| --- | --- |
| `clarion-launcher/src/catalog.rs` | 完整实现：base/action group、`unescape`、locale 回退、`OnlyShowIn`/`NotShowIn`、`Hidden`/`NoDisplay`、`TryExec`、`DBusActivatable`、MIME、`StartupWMClass`、`Actions` |
| `clarion-shell/src/recent_documents.rs::desktop_entry` | 只读 base group 的另一份 |
| `clarion-shell/src/polkit/mod.rs::match_desktop_entry` | 逐行匹配 `Name`/`Icon`/`Exec` 的第三份 |
| `clarion-shell/src/backend.rs::resolve_desktop_file/desktop_file_in` | 按 GIO id 规则找文件 |

`recent_documents` 与 `polkit` 都需要 catalog 已经解析过的字段，却各自重读文件。

### 2.3 应用目录、应用信息与窗口归属

| 位置 | 内容 |
| --- | --- |
| `clarion-launcher/src/catalog.rs` | `DesktopApp`、`AppCategory`、`AppCatalog`、搜索、建议 |
| `clarion-shell/src/mime.rs` | `DesktopApp` → `OpenWithApp` 的 UI 适配 |
| `clarion-shell/src/app.rs::window_identifiers/app_identifiers/window_matches_app` | desktop id、点号组件、`StartupWMClass` 与窗口 `app_id` 匹配 |
| `clarion-shell/src/recent_documents.rs::Identity/same_app/normalize/packed/prefixed/suffixed` | 更完整的应用身份启发式 |
| `clarion-shell/src/view.rs`、`view/macos_notifications.rs` | 各自 `trim_end_matches(".desktop")` 后查应用 |
| `src/ui/mru.rs::matches`、`clarion-core/src/session_match.rs` | 精确 `app_id` / `app_id`+title 匹配 |
| `clarion-settings/src/app.rs::discover_editors` | 硬编码二进制名在 `PATH` 里找编辑器，没有走 catalog |

### 2.4 图标与主题

| 位置 | 内容 |
| --- | --- |
| `clarion-launcher/src/icons.rs` | 完整 resolver：GTK settings、`index.theme`、`Inherits`、目录尺寸、hicolor/pixmaps、缓存 |
| `clarion-shell/src/icons.rs` | 另一套 resolver：全主题回退、`probe_theme`、明暗变体、路径 place 图标 |
| `clarion-settings/src/app.rs` | `read_gtk_setting`/`write_gtk_setting`、`theme_families`、`installed_*` |
| `src/cursor/worker.rs` | cursor 主题搜索顺序与 `index.theme` 继承 |

两套完整 resolver 的差异不是实现细节，而是产品策略：launcher 按规格读
`index.theme`，shell 扫描所有主题、对非 symbolic 名称优先位图。统一时不能简单二选一。

### 2.5 MIME、文件元数据与系统信息

| 位置 | 内容 |
| --- | --- |
| `clarion-shell/src/mime.rs::path_mime/app_supports_mime/app_accepts_paths` | 路径 MIME、`*/*` / `image/*` 匹配、拖放校验 |
| `clarion-shell/src/backend.rs::default_desktop_file` | `mime_guess` + `gio mime` 找默认应用 |
| `clarion-shell/src/file_icons.rs` | 文件类型、`user.xdg.tags`、缩略图缓存查找与 `Thumb::MTime` 校验 |
| `clarion-shell/src/dock_folder.rs` | 又一处直接 `mime_guess` |
| `clarion-shell/src/system_info.rs` | `SystemFacts`，402 行 |
| `clarion-settings/src/system_info.rs` | 同一份加 `lspci` 回退，411 行，diff 约 20 行 |

### 2.6 壁纸状态

| 位置 | 内容 |
| --- | --- |
| `clarion-shell/src/wallpapers.rs::current_wallpaper/roots` | 读 `wallpaper.json`、壁纸库目录（硬编码 `clarion-shell/wallpaper.json`） |
| `clarion-shell/src/desktop.rs::wallpaper/save_wallpaper` | 再读/写一次（走 `config_directory`） |
| `clarion-settings/src/app.rs::wallpaper_state` | 第三次读（走 `config_directory`） |

这是 Clarion 自己的状态，不是 freedesktop 标准；是否成 crate 要看后续壁纸库是否成为
独立产品，而不是只看「有三处读取」。

## 3. 目标组合：6 个核心 crate + 延迟产品 crate

### 3.1 核心 crate

| crate | 它回答的问题 | 依赖 | 消费者 |
| --- | --- | --- | --- |
| `clarion-xdg` | 桌面文件/配置/状态放在哪？怎么安全读写？ | 无 | 全部 |
| `clarion-desktop-entry` | 这个 `.desktop` 声明了什么？id 对应哪个文件？ | xdg、walkdir | catalog、polkit、backend、recent docs |
| `clarion-theme` | 当前主题是什么？图标名对应哪个文件？ | xdg、walkdir | shell、settings、launcher、compositor（cursor） |
| `clarion-file-meta` | 这个文件是什么 MIME、有什么标签/缩略图？ | mime_guess、libc | shell file icons、catalog open-with、settings（未来） |
| `clarion-app-catalog` | 安装了哪些应用？这个窗口属于哪个应用？这个文件用什么打开？ | xdg、entry、theme、file-meta | shell、launcher、settings（未来） |
| `clarion-system-info` | 这台机器是什么？ | 无 | shell About、settings |

### 3.2 消费者矩阵

| crate | shell | settings | launcher | compositor | polkit helper |
| --- | --- | --- | --- | --- | --- |
| `clarion-xdg` | ✓ | ✓ | ✓ | ✓（cursor 根） | ✓ |
| `clarion-desktop-entry` | ✓（backend/polkit/recent） | ✓（编辑器列表） | ✓ | — | ✓ |
| `clarion-theme` | ✓（图标） | ✓（主题页） | ✓（应用图标） | ✓（cursor） | — |
| `clarion-file-meta` | ✓（桌面/Dock/文件） | ✓（未来文件类型页） | ✓（文件模式） | — | — |
| `clarion-app-catalog` | ✓ | ✓（未来应用选择器） | ✓ | —（精确匹配不需要） | — |
| `clarion-system-info` | ✓ | ✓ | — | — | — |

矩阵就是合并/拆分的依据：每一列需要的集合不同，且差异是真实的构建图差异。

### 3.3 与第一版相比的合并

| 第一版 | 修订 | 理由 |
| --- | --- | --- |
| `clarion-app-identity` | 并入 `clarion-app-catalog` 的 `identity` 模块 | 身份规则需要 `DesktopApp` 的 `StartupWMClass`/`Exec`/id；真正消费窗口归属的是 shell，recent docs 已经持有 `&DesktopApp`。独立 crate 会得到一个模糊的、只有一个真实消费者的 API。若未来合成器 MRU 需要，可再从模块中拆出，API 不变。 |
| `clarion-wallpaper-store` | 不进核心；先并入 `clarion-preferences` 或延迟 | 壁纸是 Clarion 状态，不是 freedesktop 标准；只有一个 JSON schema。如果壁纸库（roots/scan/Spotlight 图片模式）成为独立产品，再建 `clarion-wallpaper`。 |
| `clarion-theme` 的 cursor | 保留为同一 crate 的 `cursor` 模块 | 同属主题解析，共享 `index.theme` 继承和根目录规则；不为此增加 feature 组合。若合成器依赖面成为问题，再拆 `clarion-cursor-theme`。 |

### 3.4 不合并的组合

| 组合 | 不合并的理由 |
| --- | --- |
| entry + theme + file-meta → 一个 `clarion-freedesktop` | 三者是不同标准、不同消费者：polkit 只要 entry，合成器只要 cursor，文件图标只要 MIME/缩略图。合并会得到一个很宽的公共 API，并把无关依赖带给每个消费者。 |
| theme → app-catalog | 合成器只需要 cursor，不应为此拉入应用扫描。 |
| file-meta → app-catalog | 文件缩略图/标签与已安装应用无关；shell 文件图标不应依赖 catalog。 |
| entry → app-catalog | polkit/backend 只需要解析或查找一个 desktop 文件，不应扫描全部应用。 |
| system-info → xdg | 用户目录约定与硬件事实是不同领域；xdg 应保持小而稳定。 |

## 4. 每个 crate 的接口与边界

### 4.1 `clarion-xdg`

**职责**：XDG 目录约定、Clarion 配置命名空间、有界读取、ini 保留式写回。

```rust
pub type Environment = HashMap<String, String>;

pub struct PlatformDirs { /* data_home, data_dirs, config_home, config_dirs, cache_home, state_home */ }
impl PlatformDirs {
    pub fn from_env(env: &Environment) -> Self;
    pub fn data_roots(&self, leaf: &str) -> Vec<PathBuf>;   // applications / icons / themes
    pub fn config_roots(&self) -> Vec<PathBuf>;
    pub fn state_home(&self) -> Option<&Path>;
}

pub struct UserDirs { /* desktop, download, documents, pictures, music, videos, ... */ }
pub fn user_dirs(env: &Environment, dirs: &PlatformDirs) -> UserDirs;

pub fn clarion_config_dir(env: &Environment) -> Result<PathBuf>; // 含 realand-shell 兼容
pub fn clarion_state_dir(env: &Environment) -> Result<PathBuf>;

pub fn read_bounded(path: &Path, max: u64) -> io::Result<Vec<u8>>;
pub fn update_ini(path: &Path, section: &str, key: &str, value: &str) -> io::Result<()>;
```

**边界**：

- 不解析 Desktop Entry、不解析 `index.theme`、不做 MIME。
- `user-dirs.dirs` 的 `$HOME` 展开、`$()`/反引号/NUL 拒绝、绝对路径要求只在这里实现一次。
- `update_ini` 保留其他键与注释，写 GTK 3/4 两份是 `clarion-theme` 的策略，不在 xdg 里。

### 4.2 `clarion-desktop-entry`

**职责**：Desktop Entry 标准。解析是**无损**的，验证/本地化是**显式**的。

```rust
pub struct DesktopEntry { /* groups */ }
impl DesktopEntry {
    pub fn parse(text: &str) -> Self;
    pub fn application(&self, locales: &Locales) -> Option<ApplicationEntry>;
    pub fn action(&self, id: &str, locales: &Locales) -> Option<DesktopAction>;
    pub fn base_group(&self) -> &EntryGroup; // recent_documents / polkit 的逃生口
}

pub struct ApplicationEntry {
    pub id: DesktopId,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    pub icon: Option<String>,
    pub exec: Option<Exec>,
    pub try_exec: Option<String>,
    pub dbus_activatable: bool,
    pub terminal: bool,
    pub categories: Vec<String>,
    pub mime_types: Vec<String>,       // 已去空、保留声明顺序
    pub keywords: Vec<String>,
    pub startup_wm_class: Option<String>,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub actions: Vec<String>,
}

pub struct DesktopId(String);           // 总是以 .desktop 结尾
impl DesktopId {
    pub fn from_relative_path(path: &Path) -> Self; // sub/app.desktop -> sub-app.desktop
    pub fn as_str(&self) -> &str;
}

pub struct Exec(String);
impl Exec {
    pub fn words(&self) -> Option<Vec<String>>;
    pub fn program(&self) -> Option<&str>;
}

pub fn find(id: &DesktopId, applications_dirs: &[PathBuf]) -> Option<PathBuf>;
pub fn scan(applications_dirs: &[PathBuf]) -> impl Iterator<Item = (DesktopId, PathBuf)>;
```

**边界**：

- 不做 `TryExec` 的 PATH 探测（catalog 的策略，可注入 probe）。
- 不做图标主题解析（theme）、不做 MIME 文件识别（file-meta）。
- `AppCategory::from_xdg` 不进这里：分类是 Clarion 的产品模型，属于 catalog。
- `Exec` 的字段码展开属于 launch，不属于 entry；entry 只提供分词与 program。

### 4.3 `clarion-theme`

**职责**：主题选择、主题族、图标解析、cursor 解析。主题是**状态 + 解析策略**，不是 UI。

```rust
pub struct ThemeState {
    pub gtk: Option<String>,
    pub icon: String,
    pub cursor: Option<String>,
}
impl ThemeState {
    pub fn detect(env: &Environment) -> Self;                  // GTK4/3 -> KDE -> hicolor
    pub fn dark_variant(&self, dark: bool, installed: impl Fn(&str) -> bool) -> Self;
}

pub struct ThemeCatalog { /* gtk / icon / cursor: Vec<ThemeFamily> */ }
impl ThemeCatalog {
    pub fn scan(env: &Environment) -> Self;
}

pub struct IconResolver { /* theme chain, index cache */ }
impl IconResolver {
    pub fn new(env: &Environment, policy: IconPolicy) -> Self;
    pub fn resolve(&mut self, name: &IconName, px: PixelSize) -> Option<IconAsset>;
}

pub struct IconAsset {
    pub path: PathBuf,
    pub format: IconFormat,   // Svg | Png | Xpm(不支持时明确)
    pub symbolic: bool,
}

pub enum IconPolicy {
    Spec,   // index.theme + hicolor + pixmaps，launcher 的规格路径
    Desktop // 全主题回退、非 symbolic 位图优先，shell 的现有观感
}

pub struct CursorResolver { /* XCURSOR_PATH / XDG / pixmaps 顺序 */ }
impl CursorResolver {
    pub fn new(env: &Environment) -> Self;
    pub fn resolve(&mut self, theme: &str, name: &str) -> Option<PathBuf>;
}

pub struct GtkSettings;
impl GtkSettings {
    pub fn theme(env) -> Option<String>;
    pub fn icon_theme(env) -> Option<String>;
    pub fn cursor_theme(env) -> Option<String>;
    pub fn set(env, key: GtkKey, value: &str) -> io::Result<()>; // 写 GTK 3/4
}
```

**边界**：

- 不做 SVG/PNG 光栅化、不做 GPUI `Image` 缓存；shell 保留这些。
- `IconPolicy` 是显式的产品策略，不允许调用方在不知情时切换。
- cursor 解码/渲染留在合成器，crate 只给路径与继承。
- **不使用 feature 区分 icons/cursor**：模块是同一领域；如果合成器必须不编译图标代码，
  再拆 `clarion-cursor-theme`。

### 4.4 `clarion-file-meta`

**职责**：文件 MIME、标签、freedesktop 缩略图缓存。只做标准，不决定「用哪个图标画」。

```rust
pub struct MimeType(String); // 小写、type/subtype
impl MimeType {
    pub fn parse(value: &str) -> Option<Self>;
    pub fn as_str(&self) -> &str;
}

pub fn mime_of(path: &Path) -> Option<MimeType>;
pub fn supports(declared: &[MimeType], actual: &MimeType) -> bool;

pub struct Tag(String);
pub fn tags(path: &Path) -> Vec<Tag>; // user.xdg.tags

pub struct ThumbnailCache;
impl ThumbnailCache {
    pub fn lookup(&self, path: &Path) -> Option<Thumbnail>;
}
pub struct Thumbnail {
    pub bytes: Vec<u8>,
    pub size: (u32, u32),
    pub original_mtime: u64,
}
```

**边界**：

- `FileKind`、`icon_name`、预览裁切/圆角/旋转留在 shell：它们是呈现策略，不是标准。
- `desktop_thumbnail` 的缓存目录、`file://` URI、MD5、`Thumb::MTime` 校验在这里统一。
- 不做应用关联列表；`open_with` 属于 catalog。

### 4.5 `clarion-app-catalog`

**职责**：已安装应用的产品模型；吸收应用身份匹配与 Open With。

```rust
pub struct CatalogOptions {
    pub desktop_names: Vec<String>,
    pub locales: Locales,
    pub icon_px: PixelSize,
    // 测试注入；生产用 PathProbe
    pub exec_probe: Box<dyn ExecProbe>,
}

pub struct AppCatalog { /* apps + index */ }
impl AppCatalog {
    pub fn load(dirs: &PlatformDirs, options: CatalogOptions) -> Result<Self>;
    pub fn apps(&self) -> &[DesktopApp];
    pub fn app(&self, id: &DesktopId) -> Option<&DesktopApp>;
    pub fn app_for_window(&self, app_id: &str) -> Option<&DesktopApp>;
    pub fn open_with(&self, path: &Path) -> Vec<&DesktopApp>;
    pub fn resolve_icons(&mut self, resolver: &mut IconResolver); // 主题切换后不重扫应用
}

pub struct DesktopApp {
    pub id: DesktopId,
    pub entry: ApplicationEntry,
    pub category: AppCategory,
    pub icon: Option<IconAsset>,
}

pub struct AppCategory(/* 语义分类，不在 catalog 里存中文标题 */);
impl AppCategory {
    pub fn from_xdg(categories: &[String]) -> Self;
}

pub mod identity {
    pub fn window_matches(window_app_id: &str, app: &DesktopApp) -> bool;
    pub struct AppIdentity; // recent documents 的强/弱身份匹配
    impl AppIdentity {
        pub fn for_app(app: &DesktopApp) -> Self;
        pub fn matches_recorded(&self, name: &str, exec: &str) -> bool;
        pub fn matches_key(&self, key: &str) -> bool;
    }
}

pub trait ExecProbe {
    fn is_executable(&self, program: &str, env: &Environment) -> bool;
}
```

**接口判断**：

- `AppCatalog` 是「应用」这个域的综合接口：load / app / app_for_window / open_with /
  resolve_icons。它不包含搜索排序（launcher 的产品逻辑）、不包含 UI 模型。
- `DesktopApp` 把「声明」和「解析结果」分开：`entry.icon` 是名称，`icon` 是当前主题
  下解析出的资产；主题切换只调 `resolve_icons`，不用重扫 `.desktop`。
- `AppCategory::from_xdg` 属于产品分类；中文标题（`工具`、`社交`）移到 shell。
- `TryExec` 通过 `ExecProbe` 注入：生产用 PATH/文件系统，测试用 `AlwaysAvailable`，
  crate 本身不启动进程。
- `default_desktop_file`（`gio mime`）不放进 catalog 核心：用一个 `HandlerLookup` trait，
  GIO 实现在 shell/launcher 侧；crate 保持纯逻辑。若后续要共享，放到
  `clarion-desktop-launch`。

### 4.6 `clarion-system-info`

**职责**：Linux 机器事实。显式探针策略。

```rust
pub struct SystemFacts { /* model, hostname, os, kernel, cpu, gpu, serial, memory, disk */ }
impl SystemFacts {
    pub fn collect(env: &Environment) -> Self;                 // 不启动进程
    pub fn collect_with_probes(env: &Environment) -> Self;     // 允许 lspci
}
pub fn format_gib(bytes: u64) -> String;
```

**边界**：

- 不做硬件轮询（电池/亮度/温度在 shell worker）。
- `collect` 与 `collect_with_probes` 分开，避免 UI 线程隐式起进程。
- 不依赖 `clarion-xdg`：机器事实不是 XDG 目录。

## 5. Cargo features：可行，但只用于「可选的重依赖/外部集成」

### 5.1 机制上的限制

Cargo feature 是**加法**的，并且在一次构建里按依赖图**取并集**：

- `cargo build --workspace` 时，只要 shell 启用了 `thumbnails`，settings 和合成器拿到的
  同一份 `clarion-file-meta` 也会启用 `thumbnails`。
- `cargo build -p clarion` 只构建合成器的图，这时 feature 才能体现差异。
- feature 名称是公共 API；每个组合都要能编译（`--no-default-features`、`--all-features`）。
- feature 不能给不同消费者提供不同的**公共类型**；它只能增删模块/实现。

因此：**feature 不是模块级依赖管理工具**。如果要让合成器真的不编译图标代码，
只有两个可靠办法：拆 crate，或接受整包。

### 5.2 本项目的 feature 策略

| crate | 建议 feature | 判断 |
| --- | --- | --- |
| `clarion-xdg` | 无 | 纯目录/IO，很小 |
| `clarion-desktop-entry` | 无 | 解析是核心契约；不按字段拆 |
| `clarion-theme` | 无 | icons/cursor/gtk 是同一领域；不按模块拆 |
| `clarion-file-meta` | 暂无 | 当前 shell 同时要 MIME 与缩略图；等出现真正只读 MIME 的消费者（CLI/设置文件类型页）再加 `thumbnails` |
| `clarion-app-catalog` | `serde`（以后） | 只有 catalog snapshot 跨 IPC 时才需要；现在不加 |
| `clarion-system-info` | 无 | 探针用运行时策略，不用 feature |
| `clarion-recent-documents`（已落地） | `sqlite`（默认关） | bundled SQLite 是重依赖，只有 Zed 格式需要；shell 显式开启 |
| `clarion-desktop-launch`（已落地） | 暂无 feature | systemd/GIO 行为目前固定；需要库消费者裁剪时再加 |
| `clarion-file-search`（延迟） | 无 | walkdir 很轻；单消费者，先不建 crate |

核心 6 个 crate 初始**不启用任何 feature**；feature 只在真实消费者出现、且能带来
可观依赖/构建收益时再加。

### 5.3 判定规则

1. **用 feature 的场景**：可选的重依赖（SQLite、图像解码）、外部进程/服务集成
   （systemd、GIO、portal）、平台后端的可选实现。
2. **不用 feature 的场景**：模块本身就是产品契约（entry/theme/catalog/identity）；
   依赖很小（walkdir、mime_guess）；feature 会改变公共类型或测试矩阵。
3. **默认值**：默认 feature 应该是 Clarion 产品需要的集合；关闭默认值只用于库消费者/CLI。
4. **测试**：有 feature 的 crate 至少跑 `--no-default-features` 与 `--all-features`；
   不引入 2^n 个格式开关。

## 6. 综合接口的设计原则

### 6.1 暴露「问题」，不暴露「步骤」

调用方应该写：

```rust
let theme = ThemeState::detect(env);
let icon = resolver.resolve(&IconName::app("firefox"), PixelSize(48));
let app = catalog.app_for_window(window.app_id.as_deref());
let apps = catalog.open_with(path);
let thumb = ThumbnailCache::new(env).lookup(path);
```

而不是：

```rust
let roots = data_roots(&env);
let theme = read_gtk_setting(&env, "gtk-icon-theme-name");
let path = probe_theme(&root.join(theme), name);
let app = catalog.apps().iter().find(|app| app.id.trim_end_matches(".desktop") == id);
```

### 6.2 用 newtype 消除当前的字符串混用

- `DesktopId`（带 `.desktop`）与 `WindowAppId`（Wayland `app_id`，不带后缀）分开。
- `IconName` 只允许单组件，拒绝 `..` 和路径分隔符。
- `MimeType` 统一小写；`ThemeName` 只允许单组件。
- `PixelSize` 夹取到合法范围；`IconAsset` 带 `Svg/Png/Symbolic` 信息，
  而不是只给 `PathBuf` 让调用方再猜。

这是当前最容易复发的 bug 类：`trim_end_matches(".desktop")`、`app_id` 与 desktop id
混用、主题名拼接路径。

### 6.3 不建「上帝对象」/总 umbrella crate

- 不提供 `clarion-desktop::Desktop` 这种把 apps/theme/files/system 全塞进去的对象；
  组合是应用层（shell/settings）的职责。
- 不提供 `clarion-desktop` umbrella crate 作为内部依赖；它会让依赖关系失真，
  并鼓励 `use clarion_desktop::*`。如果将来需要对外发布一个便利入口，只做
  `pub use`、不含逻辑，且内部仍直接依赖具体 crate。
- `clarion-launcher` 的 `pub use clarion_app_catalog as catalog` 已移除；消费者直接
  依赖 `clarion-app-catalog`。

### 6.4 策略注入而不是读全局环境

- catalog 的 `TryExec` 探测、默认应用查找、主题策略、locale、desktop names 都通过
  参数/ trait 传入；测试不读真实 `~/.config`、`/usr/share`。
- 只有最外层（shell worker、settings app、compositor 启动）负责把 `std::env`
  和真实文件系统接进来。

### 6.5 错误语义

- 「没找到」是 `Option`（合法的缺席：没有图标、没有默认应用、没有缩略图）。
- 「读到了但格式坏」是 `Result`/`Option`，由调用方决定是否降级；crate 不 panic。
- 解析入口不做隐式 IO：`DesktopEntry::parse` 只解析文本；`find/scan` 才碰文件系统。

## 7. 落盘索引与校验

缓存是派生数据，不是数据源。任何时候缓存与源文件冲突，以源文件为准；缓存损坏、过期或
版本不符只导致重建，不能阻止 UI 启动。

### 7.1 哪些值得落盘

| 数据 | 落盘 | 粒度 | 判断 |
| --- | --- | --- | --- |
| app catalog | 是 | 单文件、逐 `.desktop` 结果 | 扫描 + 解析 + TryExec 是稳定成本；逐文件 stamp 可增量 |
| icon theme index | 是 | 每主题一个文件 | 主题目录扫描 / 全主题回退最贵；路径解析与文件内容无关 |
| wallpaper library | 可选、后置 | 单文件 | 目录扫描 + 解码贵，但先测量 |
| theme selection / user dirs | 否 | — | 很小，且必须实时 |
| system info | 否 | — | 采集便宜；动态字段不应缓存 |
| MIME 静态表 | 否 | — | `mime_guess` 是编译期表 |
| 缩略图 | 用 freedesktop 缓存 | 规范自带 | 不要自建第二套 |
| tags / 默认应用 / 窗口列表 | 否 | — | 实时或外部状态 |

### 7.2 校验分四层

1. **信封**：magic、schema、algorithm、producer、target、build id。
2. **语义输入**：实际的 data/icon roots、locale 链、theme 名、policy；不要存整份环境变量。
3. **源清单**：每个源文件或主题目录的 stamp，必须是**构建时读取到的**。
4. **内容不变量**：id 唯一、action 引用存在、路径在 root 内、候选路径在主题根内、
   数量/字符串长度上限。

### 7.3 Source stamp

- 文件：绝对路径、size、`mtime_ns`、`ctime_ns`、`dev+ino`；`index.theme` 另存内容 hash。
- 目录：路径、`mtime_ns`（主题索引用；增删/改名会变）。
- 符号链接：link 自身 metadata + 目标 metadata。
- 残差：同 inode、同 size、同 mtime/ctime 的原地改写可能漏判；Linux 上 ctime 是纳秒级，
  实际风险可接受。`index.theme` 用内容 hash 消除该风险。
- **关键规则**：stamp 在读取/解析前捕获；manifest 描述 payload 实际使用的源状态。
  如果构建过程中源变了，下一次加载会因 stamp 不符而重建，而不是把旧 payload 和新 stamp 配对。

### 7.4 内容与派生分离

- Catalog 缓存**文件派生**结果：包括 `Hidden`/`NoDisplay`/`OnlyShowIn`/`Malformed`/
  `TooLarge` 等确定性结果；`OnlyShowIn` 与 `TryExec` 在加载时重新过滤
  （`TryExec` 走 `ExecProbe`），所以 PATH/`XDG_CURRENT_DESKTOP` 变化不需要让缓存失效。
- Locale 是输入（本地化 `Name`/`Comment`/`Keywords` 已写入 payload）。
- Catalog 不存 `icon_path`，只存 `icon` 名称；主题变化只重新解析图标，不重扫 `.desktop`。
- 主题索引缓存**路径候选**；图标文件内容变化不影响解析结果，所以只需目录 mtime 捕捉
  增删/改名。
- 主题选择、像素尺寸、位图/矢量偏好是查询时策略，不写进索引。

### 7.5 增量复用

- Catalog：按当前 roots 走一遍文件；path 命中且 stamp 相同的条目直接复用，新增/变化的
  重解析，删除的丢弃；负结果（`Malformed`/`TooLarge`/`Hidden`）也带 stamp 缓存，
  避免每次重启重读坏文件。I/O 错误不缓存，下次重试。
- 同 id 的优先级（先到者胜）在加载时按当前文件顺序重算，不能只信缓存的最终列表。
- 主题：每主题一个文件；只重建 `index.theme` 或索引目录 mtime 变化的主题。
- 如果整体重建比读缓存更便宜（很小目录/主题），允许直接丢弃缓存。

### 7.6 版本与「方式变化」

- `schema`：序列化布局；字段/类型变就 bump。
- `algorithm`：语义；解析、转义、locale 回退、过滤规则、分类、id 规则、候选排序、
  缩略图策略变就 bump。
- 依赖语义：`clarion-app-catalog` 的 meta 同时记录 `clarion-desktop-entry`、
  `clarion-theme`、`clarion-file-meta` 的 algorithm 常量；依赖 bump 也失效。
- `build id`：发布构建带 git commit 或 release build id，换二进制就失效；debug 默认
  关闭磁盘缓存，需要时 `CLARION_CACHE=on` 显式开。
- **机制而不是自觉**：为每类 payload 加固定 fixture 的 snapshot 测试；语义变化会让
  snapshot diff，提醒 bump algorithm。
- 不迁移旧格式：schema/algorithm 不符就忽略，下次成功构建后覆盖。

### 7.7 写入与并发

- 位置：`$XDG_CACHE_HOME/clarion/...`，否则 `~/.cache/clarion/...`；目录 0700、
  文件 0600。缓存可随时删除。
- 原子写：同目录临时文件 + `rename`；失败保留旧文件。读取用 `O_NOFOLLOW`、校验
  普通文件、大小/条目数上限。
- 并发：shell/settings/launcher 可能同时构建；`rename` 原子，后写者胜。manifest 描述
  各自构建时的源状态，旧进程覆盖新缓存只会让下一次加载发现 stamp 不符而重建，
  不会产生错误数据。
- 构建中源变化：manifest 保留构建时 stamp；下次加载必然重建。可选：写盘前再走一遍源，
  变了就放弃写，减少一次无效重建。
- 读缓存失败（缺失、损坏、schema 不符、权限）静默重建；debug 日志说明原因，不弹 UI 错误。

### 7.8 代码归属

- `clarion-xdg::cache`：缓存目录、原子写、`CacheEnvelope<T>`、`SourceStamp`、有界读取。
  如果缓存逻辑长大，再拆 `clarion-cache`。
- 域 crate 自有权重更高的东西：payload 类型、哪些字段进缓存、校验不变量、algorithm 常量。
- API 用 `CachePolicy::Disabled | Enabled(PathBuf)`；测试默认 `Disabled`，不要用 feature。

### 7.9 测试清单

- 命中：不改源，第二次加载不调用 parse/TryExec/主题扫描（用计数器断言）。
- 单文件 mtime/size/inode/ctime 变化：只重解析该文件。
- 新增/删除/改名：对应条目新增/丢弃，优先级重算。
- 损坏/截断/超大/符号链接/未知 schema/algorithm：重建。
- roots/locale/theme 名/policy 变化：重建。
- 构建中源变化：下次加载重建，不信任旧 payload。
- 原子写失败：旧缓存仍可读。
- 并发写：最终文件可解析且与源一致。
- snapshot：固定 fixture 的 payload 形状。
- 真实启动分段计时：cache hit 的校验 + JSON 解析必须明显小于重建时间，否则不落盘。

### 7.10 推荐顺序

1. 先加 debug 计时，确认 catalog/theme 各占多少启动时间；不要凭感觉缓存。
2. 主题索引缓存（最可能的大头）。
3. catalog 逐文件缓存。
4. 壁纸库缓存（可选）。
5. 其他不缓存。

### 7.11 明确不做

- 不用 TTL 作为主校验（会显示已卸载应用或旧主题）。
- 不缓存实时窗口、系统动态指标、tag、默认应用。
- 不自建缩略图仓库（用 freedesktop spec）。
- 不为文件搜索建简单索引（需要 inotify/journal 的独立设计）。
- 不把缓存当数据源；缓存丢失时行为必须与首次启动一致。

## 8. 迁移顺序

### 阶段 0：行为基线

把现有细节固化成测试：XDG roots 优先级/默认值/相对路径过滤、`user-dirs.dirs` 安全规则、
desktop id 嵌套规则、locale 回退、`Hidden`/`NoDisplay`/`OnlyShowIn`/`TryExec`、
主题继承环/尺寸选择/位图优先、窗口身份形状、`Thumb::MTime`、`wallpaper.json`
未知字段保留。

### 阶段 1：基础层

1. `clarion-xdg`：搬目录、user dirs、config/state、有界读取、ini 写回。
2. `clarion-system-info`：合并 shell/settings 两份，区分 `collect`/`collect_with_probes`。
3. 壁纸状态：先放进 `clarion-preferences` 的 `wallpaper` 模块（原子写、保留未知字段、
   `config_directory` 兼容）；**不建 `clarion-wallpaper-store`**。如果后续壁纸库
   （roots/scan/Spotlight 图片模式）成为独立产品，再拆 `clarion-wallpaper`。

### 阶段 2：标准层（可并行）

1. `clarion-desktop-entry`：解析、id、locale、actions、`Exec` 分词。
2. `clarion-theme`：以 launcher resolver 为内核，增加 `IconPolicy::Desktop` 保留 shell
   观感；合并 settings 的 GTK 读写与主题族枚举；cursor 模块。
3. `clarion-file-meta`：MIME、`user.xdg.tags`、缩略图缓存。`FileKind`/图标映射留在 shell。

### 阶段 3：产品层

1. `clarion-app-catalog`：搬 catalog，吸收 `identity` 与 `open_with`；`clarion-launcher`
   加 `pub use` 兼容。
2. 替换 shell 的零散实现：backend/polkit/recent_documents/mime；`app.rs` 窗口匹配改为
   `catalog.app_for_window` / `identity`。
3. shell 图标模块只保留 `asset`/`symbolic`/`place` 资源映射与 `IconResolver` 的渲染缓存。
4. settings：system-info、主题页、未来应用选择器接 catalog；`AppOrder` 移到
   `clarion-preferences`，去掉 `preferences → launcher` 反向依赖。

### 阶段 4：延迟产品 crate

`clarion-recent-documents`（`sqlite` feature）、`clarion-desktop-launch`（已落地）
（`systemd`/`gio` feature）、`clarion-wallpaper`（如果壁纸库成为产品）、
`clarion-file-search`（可能一直留在 launcher）。

## 9. 风险与兼容点

1. **图标观感会变**：两套 resolver 的回退顺序/位图优先级不同。用 `IconPolicy` 保留
   `Spec` 与 `Desktop` 两种策略，并加对照测试；不要未验收就把 shell 切到严格模式。
2. **XDG 根目录会变**：shell 现在只扫 `/usr/share/icons`，统一后会读到 `XDG_DATA_DIRS`；
   需要实机确认 Dock/桌面图标没有换成另一套主题的近似图标。
3. **KDE 回退**：launcher 现在不读 `kdeglobals`；统一后会读。更正确，但要记录。
4. **catalog 顺序**：`apps()` 顺序影响启动台网格、Spotlight 建议、Dock 最近应用；
   保持 data roots 顺序 + 文件排序 + 去重。
5. **TryExec 语义**：当前「相对路径/字段码无法证明缺失就当可用」；不要为了简化改成
   严格存在性检查。
6. **身份匹配**：`same_app` 的强/弱规则（后缀只对强身份开放）必须随代码搬走并用
   现有测试锁定。
7. **壁纸命名空间**：`current_wallpaper` 硬编码 `clarion-shell`，其他两处走
   `config_directory`；统一时处理 `realand-shell` 兼容与两个目录同时存在的情况。
8. **feature 组合**：有 feature 的 crate 要测无默认/全开；不要让 feature 改变公共类型。
9. **workspace feature 统一**：`cargo build --workspace` 会取并集，不要用 feature
   假设「合成器不会编译图标代码」。

## 10. 验收

```sh
cargo test --locked -p clarion-xdg
cargo test --locked -p clarion-desktop-entry
cargo test --locked -p clarion-theme
cargo test --locked -p clarion-file-meta
cargo test --locked -p clarion-app-catalog
cargo test --locked -p clarion-system-info

cargo test --locked -p clarion-launcher
cargo test --locked -p clarion-shell
cargo test --locked -p clarion-settings
cargo build --locked
```

有 feature 的延迟 crate 追加：

```sh
cargo test -p clarion-recent-documents --no-default-features
cargo test -p clarion-recent-documents --all-features
```

Shell 可见行为变化时，按 `AGENTS.md` 的发布流程安装并由用户重启确认；纯查找层搬移
不应改变 UI 测试的像素结果。

## 11. 执行时同步的记录

- `Cargo.toml`：workspace `members` 增加 `"crates/*"`，共享依赖放
  `[workspace.dependencies]`。
- `ARCHITECTURE.md`：模块职责表增加 6 个核心 crate；`clarion-launcher` 收窄为
  search/session/commands/usage/launch。
- `AGENTS.md`：Shell 代码地图补充 `crates/` 归属与查找能力入口。
- `docs/launcher-apps.md`：catalog/icon 段落标注实现位置迁移，行为契约不变。
- 记录 feature 默认值与组合测试；不要只在代码里留 `cfg(feature)` 而没有文档。
