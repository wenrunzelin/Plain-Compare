#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""界面层地基护栏（G-1 ~ G-8）。

判据来源：工程约定「界面层地基约束」G-1 ~ G-9（分层与红线的权威定义不在本仓库内）。

为什么要有这个脚本：旧栈把主题令牌做成 54 个字段，**渲染层消费者 0 个**，
照样通过了当时的 `--check-layers` —— 因为没人拦「写死颜色」这件事。
令牌做完了、接入没做，花掉的力气收益为 0。这就是那道拦网。

用法：
    python tools/check_ui_rules.py        检查；有硬违规则退出码 1
    python tools/check_ui_rules.py -v     连提示级条目也逐条打印

分级（对应 docs/CONVENTIONS.md · 界面由表长出来）：
    硬拦  G-1 颜色字面量   G-2 字号字面量   G-4 非 ui 层碰 gpui   G-6 下层拼音句
    提示  G-3 用户可见裸文案   G-8 间距尺寸 px() 字面量
    常零  G-5 Shortcut 只准出现在键表   G-7 每个 Render 视图都要有 DumpState

豁免：路径含 `theme` 的源文件（令牌表本身必须写具体数值，那是它存在的意义）。
"""

import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
CRATES = os.path.join(ROOT, "crates")

# ---------- 判据正则 ----------

# G-1：rgb(0x..) / rgb(1,2,3) / Rgba { r: .. } / 裸 6~8 位十六进制。
# `rgb(self.theme.surface)` 不命中——括号后必须是数字或 0x，这是刻意的：
# 从主题取值是唯一正解，只有字面量才该拦。
RE_COLOR = re.compile(
    r"\brgba?\s*\(\s*(?:0x[0-9A-Fa-f]{3,8}|[0-9])"
    r"|\bRgba\s*\{\s*(?:r|red)\s*:"
    r"|\b0x[0-9A-Fa-f]{6}(?:[0-9A-Fa-f]{2})?\b"
)
RE_FONT = re.compile(r"\.text_size\s*\(\s*px\s*\(\s*[0-9]")
RE_PX = re.compile(r"\bpx\s*\(\s*[0-9]")
# G-8 只该管「随字号/密度一起缩放的间距与尺寸」。下面两类**不是**：
#   - 数值 <= 1：`px(0.0)` 是收缩下限（`.min_w(px(0.0))`），`px(1.0)` 是发丝线；
#   - 圆角半径：`rounded(px(3.0))` 不随字号变，写死是对的。
RE_PX_CALL = re.compile(r"\.(\w+)\s*\(\s*px\s*\(\s*([0-9.]+)\s*\)")
G8_FREE_PROPS = {"rounded", "rounded_tl", "rounded_tr", "rounded_bl", "rounded_br"}
# G-8 只管**尺寸**，不管**间距**。
#
# 为什么把 gap / padding / margin 放掉：字号放大到 23px 时，写死的 `gap(px(2.0))`
# 不会让任何东西被裁——它只是相对变小一点，属于"比例略变"。真正会塌的是**宽高写死**：
# `.min_w(px(180.0))` 在 13px 下刚好放下"字体"}, 23px 下文字就被裁（这条 CONVENTIONS
# 里本来就写着）。判据盯着会塌的那一类，才不会变成"为了绿而到处加豁免"。
G8_SIZED_PROPS = {
    "w", "h", "min_w", "max_w", "min_h", "max_h", "size", "width", "height",
}
# 当行豁免：`// g8-ok: 理由`（必须写理由，免得变成"随手加个标记就绿了"）。
RE_G8_OK = re.compile(r"//\s*g8-ok:\s*\S+")
RE_CJK = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]")
RE_TCALL = re.compile(r"\bt!\s*\(|\bt\s*\(\s*\"")
RE_SHORTCUT = re.compile(r"\bShortcut\s*::|\bKeyBinding\s*::\s*new\b")
# G-9：裸起线程。长任务必须走 gpui 的执行器，否则取消信号到不了、
# 窗口关了线程还在跑。
RE_RAW_THREAD = re.compile(r"\b(?:std\s*::\s*)?thread\s*::\s*spawn\b")
# G-3 的排除项：这些位置的字符串不是"用户可见文案"。
#   expect / panic  —— 崩给开发者看的
#   eprintln        —— 诊断，走 stderr
#   assert          —— 测试断言，只在测试时存在
# 行级正则只能认出**写在同一行**的调用；跨行的 `assert!(\n "中文")`、
# `debug_assert_eq!(\n ...）` 由 blank_non_ui_calls() 按配对括号整段抹掉
# （保留换行，行号不变）。`debug_assert*` 也必须列进来：它们是断言，不是文案。
NON_UI_MACROS = (
    "debug_assert_eq", "debug_assert_ne", "debug_assert",
    "assert_eq", "assert_ne", "assert", "panic", "unreachable",
    "eprintln", "todo", "unimplemented",
)
RE_NON_UI_CALL_START = re.compile(
    r"(?<![A-Za-z0-9_])(?:"
    + "|".join(NON_UI_MACROS)
    + r")\s*!\s*[\(\[\{]"
    r"|\.\s*(?:expect)\s*\("
)
RE_NON_UI_TEXT = re.compile(
    r"\b(?:panic!|expect\(|eprintln!|assert!|assert_eq!|assert_ne!"
    r"|debug_assert!|debug_assert_eq!|debug_assert_ne!|unreachable!)"
)
RE_IMPL_RENDER = re.compile(r"impl\s+Render\s+for\s+(\w+)")
RE_IMPL_DUMP = re.compile(r"impl\s+DumpState\s+for\s+(\w+)")

# 键表本身就是数据，不是「裸文案」。
KEY_TABLE_FILES = {"keys.rs", "i18n.rs", "lang.rs", "locales.rs", "lang_pack.rs"}

# G-6 的排除项：**只在测试里跑的文件**。判据拦的是"core 在拼用户句子"，
# 而这两个文件里的中文是断言消息与夹具数据，一个用户也看不到：
#   tests.rs  —— `#[cfg(test)] mod tests;` 挂进来的测试模块
#   testfs.rs —— 内存假文件系统（测试替身），中文是注入的假错误与夹具名
# 不放行它们，唯一的后果是判据长期红着、被人习惯性忽略——那比不设判据更糟。
TEST_ONLY_FILES = {"tests.rs", "testfs.rs"}


def strip_comments(text):
    """把 // 与 /* */ 注释替换成等长空白，保证行号列位不变。

    不剥注释会有两类假阳性：注释里写 `rgb(0x...)` 当反例说明，以及
    「这里不许写死颜色」这种提示语里的中文。
    """
    out = []
    i, n = 0, len(text)
    state = "code"
    while i < n:
        two = text[i : i + 2]
        if state == "code":
            if two == "//":
                state = "line"
                out.append("  ")
                i += 2
                continue
            if two == "/*":
                state = "block"
                out.append("  ")
                i += 2
                continue
            out.append(text[i])
            i += 1
        elif state == "line":
            c = text[i]
            out.append("\n" if c == "\n" else " ")
            if c == "\n":
                state = "code"
            i += 1
        else:  # block
            if two == "*/":
                state = "code"
                out.append("  ")
                i += 2
                continue
            out.append("\n" if text[i] == "\n" else " ")
            i += 1
    return "".join(out)


def blank_non_ui_calls(code):
    """把断言/诊断调用（含跨行参数）整段抹成等长空白，保留换行与行号。

    只处理 `NON_UI_MACROS` + `.expect(`：这些位置里的中文字符串是崩给开发者/测试看的，
    不是界面文案。按括号配对扫描，字符串字面量与字符字面量里的括号不参与配对；
    找不到配对就不再吞（宁可漏抹一处，也不能把后面的真文案一起遮掉）。
    """
    pairs = {"(": ")", "[": "]", "{": "}"}
    chars = list(code)
    pos = 0
    n = len(code)
    while pos < n:
        m = RE_NON_UI_CALL_START.search(code, pos)
        if not m:
            break
        open_i = m.end() - 1
        closer = pairs[code[open_i]]
        stack = [closer]
        i = open_i + 1
        end = None
        while i < n and stack:
            c = code[i]
            if c == '"':
                i += 1
                while i < n:
                    if code[i] == "\\":
                        i += 2
                        continue
                    if code[i] == '"':
                        i += 1
                        break
                    i += 1
                continue
            if c == "'":
                # 字符字面量 'x' / '\n'；生命周期 'a 不动（不会含括号）
                if i + 2 < n and code[i + 1] != "\\" and code[i + 2] == "'":
                    i += 3
                    continue
                if i + 3 < n and code[i + 1] == "\\":
                    j = code.find("'", i + 2)
                    if j != -1 and j - i <= 7:
                        i = j + 1
                        continue
            if c in "([{":
                stack.append(pairs[c])
            elif c in ")]}":
                if c == stack[-1]:
                    stack.pop()
                else:
                    break
            i += 1
        if not stack and i > 0:
            end = i  # 已越过闭括号
        if end is None:
            # 配对失败：只跳过这次调用的名字，继续往后找（别遮住后续代码）。
            pos = open_i + 1
            continue
        for k in range(m.start(), end):
            if chars[k] != "\n":
                chars[k] = " "
        pos = end
    return "".join(chars)


def rs_files(base):
    found = []
    for root, dirs, files in os.walk(base):
        dirs[:] = [d for d in dirs if d != "target"]
        for f in files:
            if f.endswith(".rs"):
                found.append(os.path.join(root, f))
    return sorted(found)


def rel(p):
    return os.path.relpath(p, ROOT).replace("\\", "/")


def is_exempt_for_values(path):
    """令牌表豁免：它必须写具体色值与字号，否则整个主题层无处取值。"""
    return "theme" in rel(path).lower() or "metrics" in rel(path).lower()


def needs_scaling(line):
    """这一行的 `px(...)` 是不是**该跟着字号/密度缩放**的间距或尺寸。

    判定从宽：只要该行有一个"真正的尺寸"就报。`px(0.0)`（收缩下限、零偏移）、
    `px(1.0)`（发丝线）、圆角半径都不算——它们本来就该写死。
    """
    for prop, val in RE_PX_CALL.findall(line):
        if prop not in G8_SIZED_PROPS:
            continue
        if prop in G8_FREE_PROPS:
            continue
        try:
            num = float(val)
        except ValueError:
            return True
        # <= 1：`px(0.0)` 是收缩下限，`px(1.0)` 是发丝线。
        if num <= 1.0:
            continue
        return True
    return False


def scan_value_literals(paths):
    """G-1 / G-2 / G-3 / G-8 共用的逐行扫描。"""
    hits = {"G-1": [], "G-2": [], "G-3": [], "G-8": []}
    for p in paths:
        base = os.path.basename(p).lower()
        raw = strip_comments(open(p, encoding="utf-8", errors="replace").read())
        exempt = is_exempt_for_values(p)

        # G-1 / G-2 / G-8 扫整份文件——测试里写死色值也是坏示范。
        # 注释版留一份原文行：`// g8-ok:` 这种标记在剥注释之后就没了。
        original = open(p, encoding="utf-8", errors="replace").read().split("\n")
        for no, line in enumerate(raw.split("\n"), 1):
            if exempt:
                continue
            if RE_COLOR.search(line):
                hits["G-1"].append((rel(p), no, line.strip()))
            if RE_FONT.search(line):
                hits["G-2"].append((rel(p), no, line.strip()))
            if RE_PX.search(line) and needs_scaling(line):
                src_line = original[no - 1] if no - 1 < len(original) else ""
                if not RE_G8_OK.search(src_line):
                    hits["G-8"].append((rel(p), no, line.strip()))

        # G-3 只扫"渲染路径"：测试块与 panic/诊断输出不算用户可见文案。
        # 不这么分的话，写一条测试断言就报一次违规，判据会因为噪音被关掉。
        if base in TEST_ONLY_FILES or base in KEY_TABLE_FILES:
            continue
        code = raw
        cut = code.find("#[cfg(test)]")
        if cut > 0:
            code = code[:cut]
        code = blank_non_ui_calls(code)
        for no, line in enumerate(code.split("\n"), 1):
            if (
                RE_CJK.search(line)
                and not RE_TCALL.search(line)
                and not RE_NON_UI_TEXT.search(line)
            ):
                hits["G-3"].append((rel(p), no, line.strip()))
    return hits


def check_g4():
    """G-4：非 ui 层不得碰 gpui。依赖表 + 源码两处都查。

    依赖表里没有 gpui 时源码 `use gpui` 本来也编不过，但脚本要能在
    **编译之前**报出来——那样错误指向"这一层越界了"，而不是一堆 unresolved import。
    """
    bad = []
    for crate in ("pc-core", "pc-platform", "pc-app"):
        cargo = os.path.join(CRATES, crate, "Cargo.toml")
        if os.path.exists(cargo):
            for no, line in enumerate(
                open(cargo, encoding="utf-8", errors="replace").read().split("\n"), 1
            ):
                s = line.strip()
                if s.startswith("#") or "=" not in s:
                    continue
                if re.match(r"^gpui", s):
                    bad.append(("%s/Cargo.toml" % crate, no, s))
        src = os.path.join(CRATES, crate, "src")
        if os.path.isdir(src):
            for p in rs_files(src):
                code = strip_comments(
                    open(p, encoding="utf-8", errors="replace").read()
                )
                for no, line in enumerate(code.split("\n"), 1):
                    if re.search(r"\buse\s+gpui\b", line):
                        bad.append((rel(p), no, line.strip()))
    return bad


# 配置结构体 → 配置键前缀。加新的 `XxxSettings` 时必须在这里补一行，
# 否则它的字段会被当成"没登记"直接报出来（这正是我们想要的默认行为）。
SETTINGS_PREFIX = {
    "Settings": "",
    "UiSettings": "ui",
    "DiffSettings": "diff",
    "TextSettings": "text",
    "WindowSettings": "window",
    "LogSettings": "log",
    "FileOpsSettings": "file_ops",
}

# 明确不进选项面板、也不算遗漏的字段：键位表是表结构（`log.sources` 那种），
# M6 单独做界面。放白名单的每一条都要能说清理由。
G11_ALLOW = {
    "keymap",  # 表结构：命令→键位，不是单值，M6 做独立的键位页
    "themes",  # 表结构：主题名→{base, 角色色表}，由「颜色主题」页专门编辑
}


def _struct_keys(cfg_code):
    """从 config.rs 的 `*Settings` 结构体推导出配置键。"""
    keys = []
    for m in re.finditer(r"pub struct (\w+) \{", cfg_code):
        name = m.group(1)
        if name not in SETTINGS_PREFIX:
            continue
        prefix = SETTINGS_PREFIX[name]
        body_start = m.end()
        body_end = cfg_code.find("\n}", body_start)
        body = cfg_code[body_start: body_end if body_end > 0 else len(cfg_code)]
        # 字段要连类型一起取：顶层 `pub ui: UiSettings` 是**容器**不是配置项，
        # 不能要求它登记（漏了这条会报出 ui/diff/window/log 四个假违规）。
        for f in re.finditer(r"^\s*pub (\w+):\s*([\w:<>]+)", body, re.M):
            field, ty = f.group(1), f.group(2)
            if field in G11_ALLOW or ty in SETTINGS_PREFIX:
                continue
            keys.append(prefix + "." + field if prefix else field)
    return keys


def _block_keys(code, header, item):
    """从某个常量数组里抽 `key: "..."`。

    `header` 定位数组起点、`item` 是元素类型名——只在这个范围内抽，
    免得把别处的 `key:`（比如取值列表）一起捞进来。
    """
    at = code.find(header)
    if at < 0:
        return []
    tail = code.find("\n];", at)
    region = code[at: tail if tail > 0 else len(code)]
    out = []
    for blk in re.finditer(re.escape(item) + r" \{([^}]*)\}", region):
        hit = re.search(r'key:\s*"([\w.]+)"', blk.group(1))
        if hit:
            out.append(hit.group(1))
    return out


def check_g11():
    """G-11：配置项的**三表对账**——结构体字段 / 值的规格 / 呈现的规格。

    这是"以后加配置项都从选项模块引入"的机械保证：三处漏任何一处都报。
    为什么是三处而不是一处：值的规格归配置模块（core），呈现归装修模块（ui），
    两边分家之后，只改一边就会出现"界面上有、存不进去"或"存得进去、看不见"。
    """
    cfg = os.path.join(CRATES, "pc-core", "src", "app", "config.rs")
    spec_file = os.path.join(CRATES, "pc-core", "src", "app", "option_spec.rs")
    view_file = os.path.join(CRATES, "pc-ui", "src", "app", "option_view.rs")

    # 文件不见了就**报错**，不许静默通过——监控失效比没有监控更糟（K-14 第 4 条）。
    for f in (cfg, spec_file, view_file):
        if not os.path.isfile(f):
            return [], [(os.path.basename(f), 0, "G-11 要扫的文件不存在，判据已失效")]

    cfg_code = strip_comments(open(cfg, encoding="utf-8", errors="replace").read())
    spec_code = strip_comments(open(spec_file, encoding="utf-8", errors="replace").read())
    view_code = strip_comments(open(view_file, encoding="utf-8", errors="replace").read())

    declared = _struct_keys(cfg_code)
    specs = _block_keys(spec_code, "pub const SPECS", "OptionSpec")
    views = _block_keys(view_code, "pub const VIEWS", "OptionView")

    # 隐藏项是"明确决定不上面板"，只要求它有值的规格，不要求呈现。
    hidden = set()
    for blk in re.finditer(r"OptionSpec \{([^}]*)\}", spec_code):
        if "ValueKind::Hidden" in blk.group(1):
            hit = re.search(r'key:\s*"([\w.]+)"', blk.group(1))
            if hit:
                hidden.add(hit.group(1))

    out = []
    for k in declared:
        if k not in specs:
            out.append((k, 0, "结构体有、值的规格没有（加配置项必须登记到 option_spec）"))
        elif k not in hidden and k not in views:
            out.append((k, 0, "有了值的规格、没有呈现规格（option_view 里加一行）"))
    for k in specs:
        if k not in declared:
            out.append((k, 0, "值的规格有、结构体里没有（拼错了或字段已删）"))
    for k in views:
        if k == "keymap":
            continue  # 键位表是表结构，不走单值规格
        if k not in specs:
            out.append((k, 0, "呈现规格有、值的规格没有（界面上会有个存不进去的假控件）"))
    return out, []


# Shell 的方法数上限。**不是"超过就错"，是"超过就该看一眼"**——
# 加方法之前先问它属于 宿主/仲裁/传令 哪一类，还是又一个借住。
SHELL_FN_LIMIT = 32
SHELL_FN_WARN = 28


def check_g10():
    """G-10：Shell 不许悄悄变长（趋势指标，不作硬拦）。

    膨胀从来不是一次发生的，是"顺手加个方法"加出来的。人记不住，
    所以让脚本数。超警戒线时提示回去看 `impl Shell` 开头的分区索引。

    ⚠ 这个数字本身不是目标。有人为了让它变绿把方法合并成一个巨型函数，
    那比现在更糟——判据是**职责是否清楚**，这个数字只是提醒。
    """
    p = os.path.join(CRATES, "pc-ui", "src", "lib.rs")
    if not os.path.isfile(p):
        return 0, 0
    raw = open(p, encoding="utf-8", errors="replace").read()
    # 数方法要去掉注释（注释里的伪代码不算），数标记必须用**原文**——
    # 剥离注释后标记一个都不剩，这个脚本第一版就是这么数出 0 的。
    code = strip_comments(raw)
    start = code.find("impl Shell {")
    if start < 0:
        return 0, 0
    end = code.find("impl DumpState for Shell", start)
    body = code[start:end if end > 0 else len(code)]
    fns = len(re.findall(r"\n    fn \w+", body))
    # 标记要扫**整个 pc-ui/src**：借住内容搬去 empty_page.rs 之后，
    # 只扫 lib.rs 会数出 0，监控就悄悄失效了（这正是"判据跟着实现漂移"的老毛病）。
    markers = 0
    src = os.path.join(CRATES, "pc-ui", "src")
    for q in rs_files(src):
        markers += len(re.findall(r"// 借住（D）", open(q, encoding="utf-8", errors="replace").read()))
    return fns, markers


def check_g9():
    """G-9：pc-ui / pc-app 不许裸起线程。

    长任务一律走 `cx.spawn` / `background_executor`：
    只有这样取消信号才会在批与批之间被检查到，窗口关闭时任务也跟着停。
    裸 `thread::spawn` 起的线程没人管——用户关掉窗口它还在跑，进程退不干净，
    而且它拿不到 UI 上下文，只能靠 channel 回传，又多一层要维护的东西。
    """
    bad = []
    for crate in ("pc-ui", "pc-app"):
        src = os.path.join(CRATES, crate, "src")
        if not os.path.isdir(src):
            continue
        for p in rs_files(src):
            code = strip_comments(open(p, encoding="utf-8", errors="replace").read())
            for no, line in enumerate(code.split("\n"), 1):
                if RE_RAW_THREAD.search(line):
                    bad.append((rel(p), no, line.strip()))
    return bad


def check_g6():
    """G-6：pc-core / pc-platform 不得含中文字符串（应返回错误码 + 参数）。

    与 G-3 用同一套排除：`expect` / `panic!` 里的消息是"崩给开发者看的"，
    既不是用户文案，也不进日志字段——不该和"core 在拼用户句子"算同一件事。
    """
    bad = []
    for crate in ("pc-core", "pc-platform"):
        src = os.path.join(CRATES, crate, "src")
        if not os.path.isdir(src):
            continue
        for p in rs_files(src):
            base = os.path.basename(p).lower()
            if base in KEY_TABLE_FILES or base in TEST_ONLY_FILES:
                continue  # 键表本就是中文数据；测试文件不面向用户
            code = strip_comments(open(p, encoding="utf-8", errors="replace").read())
            # 测试里的中文断言放行：断言消息只给开发者看，不是用户文案。
            cut = code.find("#[cfg(test)]")
            if cut > 0:
                code = code[:cut]
            code = blank_non_ui_calls(code)
            for no, line in enumerate(code.split("\n"), 1):
                if RE_CJK.search(line) and not RE_NON_UI_TEXT.search(line):
                    bad.append((rel(p), no, line.strip()))
    return bad


def check_g5():
    """G-5：键位绑定只准出现在命令表定义处。

    S8 起启用。判据从 `Shortcut::` 扩到 `KeyBinding::new`——后者是 gpui 的构造方式，
    实质相同：**键位一旦散落到各个调用点，"键位可改"就变成重构而不是加界面**。
    """
    allowed = ("keymap.rs", "keys.rs", "command.rs", "commands.rs")
    bad = []
    for p in rs_files(os.path.join(CRATES, "pc-ui", "src")):
        if os.path.basename(p).lower() in allowed:
            continue
        code = strip_comments(open(p, encoding="utf-8", errors="replace").read())
        for no, line in enumerate(code.split("\n"), 1):
            if RE_SHORTCUT.search(line):
                bad.append((rel(p), no, line.strip()))
    return bad


def check_g7():
    """G-7：每个实现了 Render 的视图都要实现 DumpState。

    否则那个页面只能靠截图验收——而截图判自己的绘制结果，等于自己判自己。
    """
    renders, dumps = set(), set()
    for p in rs_files(os.path.join(CRATES, "pc-ui", "src")):
        code = strip_comments(open(p, encoding="utf-8", errors="replace").read())
        renders.update(RE_IMPL_RENDER.findall(code))
        dumps.update(RE_IMPL_DUMP.findall(code))
    return sorted(renders - dumps)


def main():
    verbose = "-v" in sys.argv or "--verbose" in sys.argv
    if not os.path.isdir(CRATES):
        print("[错误] 找不到 crates 目录：%s" % CRATES)
        return 2

    # 只扫 pc-ui：G-1/G-2/G-3/G-8 都是「界面怎么写」的判据。
    # pc-app 的 `--help` 不在此列：它在语言包加载之前就要能打印，面向排障场景；
    # 若将来要本地化 CLI，那是「在 main 之前加载语言包」的另一件事，不是界面文案。
    visible_layer = rs_files(os.path.join(CRATES, "pc-ui", "src"))

    hits = scan_value_literals(visible_layer)
    g4 = check_g4()
    g6 = check_g6()
    g5 = check_g5()
    g9 = check_g9()
    g7 = check_g7()
    shell_fns, borrow_markers = check_g10()
    g11_items, g11_errors = check_g11()

    print("扫描 %d 个 .rs（pc-ui + pc-app 可见层）" % len(visible_layer))

    hard = 0

    def section(rule, title, items, is_hard, limit=30):
        nonlocal hard
        status = "通过" if not items else ("**违规 %d 处**" % len(items))
        print("\n%s %s → %s" % (rule, title, status))
        for where, no, text in items[:limit]:
            print("   %s:%d  %s" % (where, no, text[:100]))
        if len(items) > limit:
            print("   … 另有 %d 处" % (len(items) - limit))
        if is_hard:
            hard += len(items)

    section("G-1", "颜色字面量（应走 theme.color(Role::X)）", hits["G-1"], True)
    section("G-2", "字号字面量（应走 theme.font_size(FontRole::X)）", hits["G-2"], True)
    section("G-4", "非 ui 层不得 use gpui", g4, True)
    section("G-6", "pc-core / pc-platform 不得含中文字符串", g6, True)

    # S8 起 G-5 也转硬拦：键位绑定只准在 commands.rs。
    section("G-5", "键位绑定只准出现在命令表定义处", g5, True)
    section("G-9", "不许裸起线程（长任务走 gpui 执行器）", g9, True)
    g7_items = [(x, 0, "缺 impl DumpState for " + x) for x in g7]
    section("G-7", "每个 Render 视图都要有 DumpState", g7_items, False)

    # S6 起 G-3 转硬拦：文案层已建立，界面里不该再有裸中文。
    section("G-3", "用户可见裸文案（应走 i18n.t(keys::X)）", hits["G-3"], True)

    # G-8 仍是提示级：密度档已就位，但间距还允许少量 px() 微调
    n8 = len(hits["G-8"])
    print("\nG-8 间距/尺寸 px(<数字>)（提示级，密度档完善后转硬拦）→ 命中 %d 处" % n8)
    if verbose:
        for where, no, text in hits["G-8"][:20]:
            print("   %s:%d  %s" % (where, no, text[:100]))

    # G-11 硬拦：配置项必须三表齐全（结构体 / 值的规格 / 呈现规格）
    section(
        "G-11",
        "配置项三表对账（结构体 / option_spec 值的规格 / option_view 呈现规格）",
        g11_items + g11_errors,
        True,
    )

    # G-10 是趋势指标：只在超过警戒线时说话，平时不占版面
    verdict = "正常" if shell_fns <= SHELL_FN_WARN else "**偏多，先看分区索引**"
    print("\nG-10 Shell 方法数（提示级）→ %d 个（警戒线 %d，上限 %d）%s"
          % (shell_fns, SHELL_FN_WARN, SHELL_FN_LIMIT, verdict))
    print("     借住（D）标记 %d 个 —— 这个数只该减、不该增" % borrow_markers)
    if shell_fns > SHELL_FN_WARN:
        print("     加方法前先问：它属于 宿主/仲裁/传令 哪一类？都不是就别加在 Shell 里。")

    print("\n" + "=" * 62)
    if hard:
        print("结果：**%d 处硬违规**（G-1~G-6 / G-9 / G-11）。" % hard)
        print("修法：取色走 theme.color(Role::X)，字号走 theme.font_size(FontRole::X)，")
        print("      文案走 i18n.t(keys::X) 并在两个 .lang 里各加一条；")
        print("      数值集中到 crates/pc-ui/src/theme.rs 与 metrics.rs（按豁免规则允许写具体数值）。")
        return 1
    print("结果：通过（G-1~G-6 / G-9 / G-11 全部 0 违规）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
