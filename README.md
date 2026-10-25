# Plain Compare

一个轻量的文件夹与文本比较工具（参照 Beyond Compare 的基础功能），开源免费可商用。

- 技术栈：Free Pascal + Lazarus LCL（Windows x64 首发，后续交叉编译 Linux ARM64）
- 许可：MIT（见 [LICENSE](LICENSE)）
- 版本：0.1.0（开发中）

---

## 目录结构

```
PlainCompare/
├── src/
│   ├── app/           ← app 层：程序入口、全局协调、生命周期
│   ├── ui/            ← ui 层：窗口、控件、交互事件
│   ├── core/          ← core 层：纯算法纯逻辑（严禁 uses LCL）
│   └── platform/      ← platform 层：文件系统/回收站/右键菜单适配
├── tests/
│   ├── core/          ← core 层单元测试（FPCUnit，无需图形环境）
│   └── platform/      ← platform 层集成测试
├── build/             ← 构建中间产物（.ppu/.o）
├── output/            ← 编译输出（可执行文件）
│   └── win64/{debug,release,test}/
├── res/
│   └── lang/          ← 多语言 .po 文件
├── config/            ← 用户配置（plaincompare.ini、history.dat）
├── local/             ← 本地运行时数据（缓存、临时文件）
├── docs/              ← 设计文档（00-07，权威基线）
├── build.pas          ← 构建脚本（Pascal 编写）
└── LICENSE / README.md
```

---

## 构建

构建脚本用 Pascal 编写（`build.pas`），零第三方依赖，只调用本机 FPC 工具链。

```bash
# 1. 编译构建脚本本身
fpc build.pas

# 2. 编译主程序
build.exe --target=win64 --mode=debug      # 开发版
build.exe --target=win64 --mode=release    # 发布版

# 3. 编译并运行单元测试
build.exe --target=win64 --mode=test
build.exe --target=win64 --mode=test --run

# 4. 分层静态检查（core 层不得依赖 LCL）
build.exe --check-layers

# 5. 查看工具链信息
build.exe --info

# 6. 帮助
build.exe --help
```

默认参数为 `--target=win64 --mode=debug`。

> 交叉编译 Linux ARM64（`--target=linux-arm64`）需要先安装 FPC 交叉编译器，见 S8 阶段。

---

## 架构约束（硬性）

依赖方向单向：`app → ui → core → platform`。

- **core 层严禁 `uses` 任何 LCL 单元**（`Forms`、`Controls`、`Graphics`、`Dialogs`、`LCLIntf`、`LCLType`、`LResources`、`Interfaces` 等）。
  这条规则由 `build.exe --check-layers` 机械守护，并在每次编译前自动执行。
- platform 层只依赖 FPC RTL，不依赖 LCL；Windows / Linux 分支必须同时有实现。
- ui 层不得写中文字面量（用户可见文本一律走多语言资源）。

---

## 文档

设计文档位于 `docs/`，共 8 份，构成项目设计基线：

| 编号 | 文档 |
|------|------|
| 00 | 文档导读与决策清单 |
| 01 | 需求规格说明书 |
| 02 | 系统架构设计 |
| 03 | 核心逻辑与算法设计 |
| 04 | 界面与交互设计 |
| 05 | 技术决策记录 |
| 06 | 工程规范与流程 |
| 07 | 路线图与里程碑 |

---

**作者**: wenrunzelin  
**邮箱**: [582836313@qq.com](mailto:582836313@qq.com)
