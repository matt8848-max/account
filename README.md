# 记账软件

个人记账软件：记录每一笔转入/转出，按月份查看收支与结算余额，并可将指定交易对象、指定月份区间的流水导出为 Excel。

- **单用户、无账号体系**：数据只保存在自己电脑上的 SQLite 文件里
- **客户端-服务器（C/S）架构**：计算端（`account_server`）负责存储与统计，客户端（`account_client`）负责展示
- **桌面客户端使用 GPUI + GPUI Kit**：原生渲染，不再依赖 WebView / 浏览器内核

当前版本 **0.7.1**，开源协议 **MIT**。

## 支持平台

| 平台 | 客户端（account_client） | 计算端（account_server） |
|---|---|---|
| Windows 10/11（x64） | ✅ GPUI 桌面应用 | ✅ |
| Linux（x64） | ✅ GPUI 桌面应用（需 Vulkan / Wayland 或 X11） | ✅ **静态二进制，不依赖系统动态库** |
| macOS（Apple Silicon / arm64） | ✅ GPUI 桌面应用 | ✅ |
| 浏览器（WebAssembly） | ❌ 0.5.0 起不再提供 | — |
| Android / iOS | ❌ **不支持手机端** | ❌ |

> 0.5.0 移除了 Dioxus 与 Web 版：GPUI 的 wasm 支持仍属实验性，不作为正式分发路径。

## 功能

### 交易记录
- 以「交易组」为单位记账：一个组可包含多条转入/转出记录，便于记录一次拆分消费
- 支持跨月组：同一组的记录可以分布在不同月份
- 按时间范围、交易对象筛选；进入页面自动刷新
- 日期/时间使用 gpui-kit 日历选择器，无需手输
- 交易对象选择支持搜索（对象多时按名称/货币过滤），并以弹出窗口选择转入/转出对象
- 转出与转入都选中后自动校验货币：一致自动填入，不一致提示并清空转入方
- 「复制上一行」可快速复用上一行的转出/转入/货币类型/日期
- 记录排序切换（从新到旧 / 从旧到新）；每条记录显示所属组名
- 金额输入框失去焦点时自动校验：非法输入（非数字、0、负数）清空，合法输入保留
- **编辑单条记录**：点「✎ 编辑」把该行切换为编辑控件（转出/转入、金额、货币、时间、备注、预授权）；
  同月原地更新，跨月自动迁移月表（组归属不变）
- **预授权记录**：标记「已预定但尚未完成」的交易，记录行以暖色底 +「预授权」标签区分
- 三个操作页均支持纵横双向滚动条、内容左上对齐
- 删除单条记录 / 整个组前弹出确认框，余额与对象月度明细自动回滚
- 创建失败时保留已录入内容，只有创建成功后才清空表单

### 交易对象与货币
- 管理交易对象（如「支付宝」「微信钱包」「现金」）与货币（如 RMB、USD）
- **支持重命名交易对象与货币**：后端提供 `rename` 接口，前端同步更新对象列表、记录与统计缓存
- 新增记录时自动联动余额：转出方减少、转入方增加；删除时自动回滚
- 禁止跨币种交易；被引用的货币与交易对象不可删除

### 数据统计
- 默认查询范围为**近一年**（当前月往前 11 个月 ~ 当前月，共 12 个月）
- 选择多个交易对象与月份区间，查看每个对象的逐月收入、支出
- 横向卡片内为表格：月份、收入、收入环比、收入同比、支出、支出环比、支出同比、结算余额（斑马纹）
- 所选范围内没有交易的月份记为 0；环比/同比只在基准月份早于账号开始记账月份时留空，基准值为 0 时显示 N.A.
- **逐月结算余额**：从当前余额出发按月份倒推，得到每月月末余额
- 卡片标题同时显示**含预授权余额**与**不含预授权余额**（后者 = 当前余额减去所有预授权记录的净影响）
- 双栏选择：左侧可搜索列表点「添加」，右侧已选列表可「踢出」
- **📈 画图**：按当前对象与月份生成桑基图/流向图，主要对象以「组」框展示，
  左侧净流入、右侧净流出；次要对象只保留与其相关的流向，双向往来按净额合并

### 导出 Excel（.xlsx）
在「数据统计」页选择交易对象与月份后点击 **📤 导出**：

1. 弹出确认框，列出导出的交易对象与时间区间，并可选（默认不勾选，勾选后必定生成对应 sheet）：
   - 交易对象卡片（独立 sheet，带自动筛选）
   - 桑基图/流向图（独立 sheet）
2. 选择保存位置（桌面原生「另存为」对话框）
3. 后台生成并写盘，进度显示在底部状态栏

每个交易对象各自生成一个 sheet：标题行合并 A~I、表头自动筛选并冻结前两行、流水按交易时间排序；金额列由原始分子/分母计算。卡片与流向 sheet 同样保留原始分子/分母。

### 使用说明页
- 侧栏「📖 使用说明」页顶部有四个分页按钮：介绍 / 服务器 / 客户端 / 二合一版本特色
- 内容读取 `account/assets/howtouse/*.md` 并以 Markdown 渲染

### 二合一版本
- 单个 exe（`account_combined`），主线程运行客户端、后台线程运行内置服务器（默认参数）
- Windows 下隐藏终端；关闭客户端默认连带关闭服务器
- 不需要单独启动服务端，打开后使用默认地址 `https://127.0.0.2:3000` 连接即可

### 版本更新提醒
客户端**启动时检测一次** GitHub 最新发布版本，结果显示在底部状态栏：

- 有新版本（红色）：点击用浏览器打开发布页
- 已是最新（绿色）：点击重新检测
- 检测失败（灰色）：点击重试

### 底部状态栏
- **后端连接**：存活 / 失联（绿色 / 红色），点击展开详情（地址、版本、上次探测时间、间隔）
- **检测更新**：见上
- **提示信息与进度**：操作结果、导出进度都在这里显示

### 连接页与后端开关
- 连接页为五行布局：标题 / 地址 + HTTP 版本 / 默认地址提示 / 如何启动服务器简短说明 / 连接·断开·关闭服务器 / 信息提示
- **单客户端令牌**：计算端只保留一个令牌，只与持正确令牌的客户端通信；已有客户端连接时，
  第二个客户端会提示「已有其他客户端连接」。令牌 5.5 分钟失效、每次访问自动续期；
  失效且无法恢复时客户端自动返回连接页
- **HTTP 版本可选**：`HTTP/2`（服务端默认）或 `HTTP/3`（服务端以 `--http-version 3` 启动）
- 「连接」兼任进入/返回主页面；「断开」只断开网络；「关闭服务器」需二次确认
- 桌面端关闭窗口时若仍处于连接状态，会弹窗询问是否关闭后端服务器；选择「关闭服务器并退出」则发送关闭指令
- 二合一版本关闭客户端时默认直接关闭内置服务器并退出（不弹询问）

## 快速开始

### 方式一：使用发布包

1. 在 [Releases](https://github.com/matt8848-max/account/releases) 下载：
   - `account_server-<平台>.zip` / `.tar.gz`：计算端（Linux 版为静态二进制）
   - `account_client-<平台>.zip` / `.tar.gz`：桌面客户端
   - `account_combined-<平台>.zip` / `.tar.gz`：二合一版本（单 exe，内置服务器，隐藏终端）
2. 分离版：先启动计算端 `account_server`（首次运行会在同目录创建 `account.db` 与自签名证书 `certs/`），再启动客户端 `account_client`，输入后端地址 `https://127.0.0.2:3000` 并点击「连接」
3. 二合一版：直接启动 `account_combined`，它会同时以内置线程启动服务器，点击「连接」即可

**HTTP/3 示例**：

```bash
# 计算端用 QUIC 启动（UDP 3000）
account_server --http-version 3
# 客户端连接页选择「HTTP/3」后再连接
```

> 未签名可执行文件可能触发系统提示：Windows SmartScreen 选择“仍要运行”；macOS 首次需右键「打开」。

### 方式二：从源码构建

环境要求：`cargo/rustc 1.92+`（edition 2024）。**不再需要 dioxus-cli 或 wasm32 目标**。

**Linux 额外系统依赖**（仅桌面客户端；计算端不启用 `client` 特性，不需要 GUI 库）：

```bash
sudo apt-get install -y pkg-config gcc g++ clang \
  libfontconfig-dev libwayland-dev libxkbcommon-x11-dev \
  libx11-xcb-dev libssl-dev libzstd-dev \
  libwebkit2gtk-4.1-dev libasound2-dev \
  vulkan-validationlayers libvulkan1
```

```bash
cd account

# 计算端（默认 127.0.0.2:3000，数据库与 account_server 同目录）
cargo run --bin account_server
cargo run --bin account_server -- --ip 127.0.0.1 --port 3001 --db data/custom.db
cargo run --bin account_server -- --http-version 3
cargo run --bin account_server -- --help

# 桌面客户端（开发运行，需要 client 特性）
cargo run --bin account_client --features client

# 二合一版本（单 exe，主线程客户端 + 后台线程服务器，隐藏终端）
cargo run --bin account_combined --features client
```

## 使用说明

1. **准备基础数据**：「对象/货币」页先建货币，再建交易对象并填写初始余额
2. **记账**：在「交易记录」页新建交易组，填写组名与若干条转入/转出记录
3. **查看**：按时间范围与交易对象筛选记录；余额随记录自动联动
4. **改名**：对象/货币列表点击「✎」内联重命名
5. **统计**：在「数据统计」页选择对象与月份，点「🔍 查对象统计」
6. **导出**：同一页面选择对象与月份后点「📤 导出交易记录」
7. **关闭后端**：终端 `Ctrl+C`，或连接页「⛔ 关闭服务器」；桌面端直接关窗也会关闭后端

## 数据与安全

- **数据存储**：SQLite 单文件、交易记录按月分表；对象月度明细按年分表
  `counterparty_monthly_YYYY`，**没有交易的月份不建行**，默认 `account.db`
- **金额精度**：`i128 / i128` 定点数，禁止浮点；数据库以 TEXT 保存分子/分母
- **传输安全**：HTTPS；HTTP/2（TCP）或 HTTP/3（QUIC）由启动参数选择；首次启动自动生成自签名证书
- 桌面客户端与后端之间跳过自签证书校验（本地自用场景）
- **自动备份**：后端启动时会在数据库同目录的 `__BACKUP/` 中备份一次数据库，默认最多保留 10 份（`--backup-count <数量>` 可调整，超出时删除最旧备份）
- **空闲页回收**：若 `__BACKUP/vacuum.marker` 缺失或距上次记录超过 45 天，会在备份后执行 `VACUUM` 回收空闲页并更新标识

## 版本与发布（CI）

- 推送到 `main` 分支触发 `.github/workflows/release.yml`
- 版本号取自 `account/Cargo.toml`，工作流自动以其作为 tag 创建 Release（tag 已存在则只构建不发版）
- 产物：计算端（Windows / **Linux 静态 musl** / macOS arm64 可选）、桌面客户端（Windows / Linux / macOS arm64 可选）、二合一版本（Windows / Linux / macOS arm64 可选，单 exe）
- 不再构建 WebAssembly 产物；CI 不再安装 dioxus-cli

## 开发与测试

```bash
cd account
cargo test --features client      # 单元测试（SQLite 内存库，不产生临时文件）
cargo clippy --all-targets --features client
cargo fmt
```

代码结构（单包三 bin）：

```text
account/
├── bin/account_server.rs   # 计算端启动器（调用 server::launch，CLI 参数）
├── bin/account_client.rs   # GPUI 桌面客户端启动器
├── bin/account_combined.rs # 二合一版本启动器（单 exe，后台线程内置服务器，默认参数）
├── build.rs                # Windows：把 assets/icon.ico 编入 exe 资源（ID=1）
├── assets/                 # 全部图片资产（窗口/安装包图标）
│   └── howtouse/           # 使用说明页 Markdown 文本
└── src/
    ├── lib.rs              # 只注册 server / ui
    ├── server.rs           # 后端父模块（只注册/导出）
    ├── server/
    │   ├── money.rs        # i128 定点数、Display/FromStr、判等/排序、四则运算
    │   ├── models.rs       # 数据模型（含对象月度明细）
    │   ├── export.rs       # xlsx 纯逻辑
    │   ├── api.rs          # 路由、AppState、Shutdown
    │   ├── auth.rs         # 单客户端令牌
    │   ├── backup.rs       # 自动备份、数量裁剪、45 天空闲页回收
    │   ├── launch.rs       # 服务器启动逻辑（CLI / 默认配置 / HTTP2&3）
    │   └── db.rs + db/     # schema/迁移、月表、counterparty_monthly_YYYY
    └── ui.rs + ui/         # GPUI 客户端（父模块只注册/导出）
        ├── app.rs          # 根视图 AccountApp
        ├── app_state.rs    # 纯状态与函数（含测试）
        ├── date.rs         # DatePicker 日期/月份选择封装
        ├── assets.rs       # 项目 assets + gpui-kit 资产源、窗口图标
        ├── http.rs         # HTTP/2 与 HTTP/3、连接会话
        ├── launch.rs       # 桌面端启动逻辑（client / combined 共用）
        ├── connect.rs / howto.rs / records.rs / master.rs / stats_page.rs
        ├── sankey.rs       # 桑基图/流向图（纯 div 绘制）
        ├── export.rs / status_bar.rs / update.rs / confirm.rs
        └── main_layout.rs
```

## 许可证

本项目以 **MIT** 协议开源，详见 [LICENSE](LICENSE)。
