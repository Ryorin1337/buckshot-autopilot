# Buckshot Autopilot

面向 **《恶魔轮盘》（Buckshot Roulette）单人模式 / 无尽模式** 的纯原生桌面悬浮窗与 Expectimax 自动托管工具。

> **重要提醒：仅限单人模式（Story / Double or Nothing）使用，请勿打开多人联机模式。**
> 软件内置场景级硬拦截：一旦检测到进入多人大厅或联机场景，立即强制切回手动、清空待执行队列并断开同步与操作。

---

## 下载即用（Windows x64）

前往右侧 **[Releases](https://github.com/Ryorin1337/buckshot-autopilot/releases)** 下载最新压缩包 `buckshot-autopilot-v0.1.0-windows-x64.zip`：

1. 解压到任意文件夹（保持 `buckshot-autopilot.exe` 与 `godot/` 在同一级目录下）。
2. 双击运行 `buckshot-autopilot.exe`，软件会自动从 Steam 注册表与库目录探测《恶魔轮盘》安装路径。
3. 点击面板里的 **启动单人游戏** 按钮即可进入游戏（默认使用 OpenGL3 兼容模式启动，避开部分 NVIDIA 驱动下的 Vulkan 启动闪退；如需切回默认渲染器可在设置里关闭）。

---

## 核心特性

- **纯 Native 单文件客户端（Rust + `egui`）**：零 Electron / 零 WebView，单个 5MB 原生程序，无边框透明置顶，支持透明度调节、迷你折叠条、鼠标穿透（`F9`）与随时隐藏（`F10`）。
- **多核 Rust Expectimax 求解引擎**：
  - 栈上 `Copy` 紧凑状态 + 位打包 `StateKey` + `FxHashMap` 精确缓存，零堆分配热路径。
  - 根节点统一深度迭代加深（IDDFS）+ 多核并行搜索（`std::thread::scope`）+ Star1 上下界剪枝 + 同回合可交换道具去重 + 连招静止搜索（Quiescence Extension），在满桌 8v7 道具局面下保持高效深搜与正确连招顺序（先看弹再锯管/逆转）。
  - 严禁任何截断、剪枝或静止搜索结果写入持久精确缓存，彻底杜绝缓存污染。
  - 可在设置面板切换每步思考时长（`50ms / 150ms / 350ms / 800ms`），并在庄家回合与动画期间暂停无效计算。
- **贴合 Steam 原版规则**：
  - 自动识别 **剧情模式（Story）** 与 **无尽模式（Double or Nothing）**，分别匹配原版 `DealerIntelligence.gd` 的庄家决策逻辑与第 3 局剪电线无法回血规则；过期药采用原版 `50% / 50%` 概率。
  - 完整支持 **肾上腺素偷取并立即生效** 阶段独立求解，以及残局保道具平分策略（不浪费满血抽烟或多余道具）。
  - 无尽模式 **翻倍或拿钱（Double or Nothing）** 支持在界面设置目标金额，低于目标自动选 `YES`，达到目标自动选 `NO`。
- **实时弹匣与逻辑推断显示**：
  - 顶部醒目标注剩余 **实弹数 / 空弹数 / 第 1 发实弹概率**。
  - 8 槽霰弹架同时展示直接看到的弹种（`实 / 空`）以及根据剩余数逻辑确切推算出的弹种（`推实 / 推空`，含逆转器翻转状态）。
- **零修改 Steam 原文件 + 严格公平视野**：
  - 通过 Godot 4.1.1 原生 `--script` 挂载 [godot/bootstrap.gd](godot/bootstrap.gd) 与 [godot/autopilot_bridge.gd](godot/autopilot_bridge.gd)，不修改 `.exe` / `.pck`，不读进程内存；正常从 Steam 启动即为纯净原版。
  - 仅同步玩家肉眼可见的信息（装弹总数、退弹弹壳颜色与扣血交叉校验、放大镜看到的弹壳、一次性手机字幕文本、桌面道具与血量），绝不偷看隐藏弹序。
  - 检测到游戏为独占全屏时自动切换为无边框全屏，避免悬浮窗被系统遮挡。

---

## 全局快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `F8` | 随时切换 **自动托管 (AUTO)** ↔ **手动提示 (MANUAL)** |
| `F9` | 开关 **鼠标穿透**（手动操作时不遮挡游戏点击） |
| `F10` | **显示 / 隐藏** 透明悬浮窗 |

---

## 从源码构建

环境要求：Windows 10/11 + Rust 工具链（MSVC）+ Steam 正版《恶魔轮盘》。

```powershell
# 运行全套 Rust 引擎、连招回归、性能基准与桥接单测（共 17 项）
cargo test --release

# 编译 Release 原生程序
cargo build --release

# 运行悬浮窗
.\target\release\buckshot-autopilot.exe
```

---

## 目录结构

```text
├── Cargo.toml
├── Cargo.lock
├── godot/
│   ├── bootstrap.gd          # Godot 4.1.1 --script 零入侵启动入口
│   └── autopilot_bridge.gd   # 公平视野状态追踪 + WebSocket 客户端 + 多人模式硬拦截
└── src/
    ├── main.rs               # 程序入口（透明置顶窗口 + 全局热键 + 本地桥接服务）
    ├── hotkeys.rs            # Win32 RegisterHotKey 全局快捷键监听线程
    ├── engine/               # 纯 Rust 多核 Expectimax 引擎（Star1 + Quiescence + 16 项单测）
    ├── bridge/               # WebSocket 服务端、AUTO/MANUAL 调度器、Steam 探测启动器
    └── ui/                   # egui 透明战术悬浮窗与 8 槽霰弹架绘制
```
