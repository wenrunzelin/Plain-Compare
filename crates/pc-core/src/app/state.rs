//! 程序现场（`state.json`）。
//!
//! 判据（见 `docs/CONVENTIONS.md` · 两处落盘）：**人有主意 → config；程序有记性 → state。**
//! 本文件只管 state：会话栈、窗口位置、视图现场。用户决策（主题、语言、键位）不在这里。
//!
//! 五条纪律：
//!
//! 1. **纯数据、不碰磁盘**：解析、夹取、屏幕外校正全在这里，用字符串与矩形数组测；
//!    IO 在 `pc-app`（读）与 `pc-platform`（原子写、留档）。这样"旧文件读进来对不对"
//!    能写成单测，而不是靠手工试（见 `docs/CONVENTIONS.md` · 谁碰磁盘）。
//! 2. **存逻辑像素**，不存物理像素：DPI 一变物理像素就跟着变，逻辑像素才是
//!    "用户看到的大小"。存物理像素的话，150% 缩放的机器上恢复出来的窗口会小一圈。
//! 3. **列宽按列名存，不按序号**：序号随列增删漂移。旧栈 8 处列宽只赋值从不读回，
//!    等于没做——这正是本文件存在的理由。
//! 4. **越界不拒绝、要留痕**：改坏一个数不该丢掉整份现场，夹回并报告（同 config）。
//! 5. **版本靠 `format` 号判断**，不靠"猜哪个键缺了"。文件里是更高版本时**不猜也不覆盖**，
//!    由调用方留档——那可能是新版本写的，硬读会丢掉它认识而我们不认识的字段。

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::command::ModuleKind;
use crate::error::ErrCode;

/// 本代码认识的状态版本。
///
/// 2：历史会话记录里 `rules.text.ignore_eol = false` 的旧快照一次性迁移为 `true`
///（与配置 format 1→2 同一口径：行尾是文件格式，不算内容差异）。
pub const SUPPORTED_FORMAT: u32 = 2;

/// 会话上限，沿用旧版 `autokeep` 的 100 条。
pub const MAX_SESSIONS: usize = 100;

/// 视图条数上限。视图由页面决定，但文件大小不该被它无限撑大。
pub const MAX_VIEWS: usize = 32;

/// 会话树宽度的取值范围（逻辑像素）。
///
/// 下限比旧栈的 150 再低会连"用户保存"四个字都放不下；上限不让它超过窗口
/// 六成（窗口宽未知时按 640 封顶），否则一拖就把右侧内容挤没。
pub const TREE_WIDTH_RANGE: (f64, f64) = (150.0, 640.0);

/// 首次运行时的树宽（与 `Metrics::tree_width` 的默认值一致）。
pub const DEFAULT_TREE_WIDTH: f64 = 250.0;

/// 列宽取值范围（逻辑像素）。下限是"再窄就连字头都看不见"，上限是"再宽屏幕放不下"。
pub const COLUMN_WIDTH_RANGE: (f64, f64) = (16.0, 2000.0);

/// 首次运行 / 尺寸不可信时的窗口大小。
pub const DEFAULT_SIZE: (f64, f64) = (900.0, 560.0);

/// 窗口最小尺寸。再小连标题栏上的按钮都挤在一起。
pub const MIN_SIZE: (f64, f64) = (480.0, 320.0);

/// 首次运行时的窗口位置。
pub const DEFAULT_POS: (f64, f64) = (120.0, 120.0);

/// "至少露出这么多，用户才拖得回来"。
///
/// 阈值取 64×32 而不是"只要与屏幕有 1 像素交集"：1 像素可见的窗口在用户眼里
/// 等于丢了，而人没法抓住一条 1 像素的标题栏把它拖回来。
/// ⚠ 这是按"标题栏最小可抓宽度"估的，多显示器实测后再校准（见 `docs/CONVENTIONS.md` · 屏幕外校正）。
pub const MIN_VISIBLE: (f64, f64) = (64.0, 32.0);

/// 一块矩形区域（逻辑像素）。用于描述屏幕与窗口的几何关系。
///
/// 自己定义而不复用平台类型：本文件的判定要能在没有窗口系统的环境里测。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// 与另一块矩形的交叠尺寸；不相交时为 `(0, 0)`（不是负数）。
    ///
    /// 不相交返回 0 而不是负值：调用方拿去做"可见面积"判断，负数会让
    /// `max` 比较出现"越远越大"的荒谬结果。
    pub fn intersection(&self, other: &Rect) -> (f64, f64) {
        let w = (self.x + self.w).min(other.x + other.w) - self.x.max(other.x);
        let h = (self.y + self.h).min(other.y + other.h) - self.y.max(other.y);
        (w.max(0.0), h.max(0.0))
    }

    /// 把 `size` 大小的窗口**居中放进**这块区域，并保证不越界。
    ///
    /// 不越界这一条是必须的：屏幕比窗口还小时，单纯居中会把四边都放到屏幕外，
    /// 用户只看到中间一块——比"靠左上角"更糟，因为连拖动点都找不到。
    pub fn center(&self, size: (f64, f64)) -> (f64, f64) {
        let w = size.0.min(self.w);
        let h = size.1.min(self.h);
        (self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0)
    }
}

/// 窗口现场。**全部逻辑像素。**
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: DEFAULT_POS.0,
            y: DEFAULT_POS.1,
            width: DEFAULT_SIZE.0,
            height: DEFAULT_SIZE.1,
            maximized: false,
        }
    }
}

impl WindowState {
    pub fn size(&self) -> (f64, f64) {
        (self.width, self.height)
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.width, self.height)
    }

    /// 屏幕外校正。
    ///
    /// 场景（见 `docs/CONVENTIONS.md` · 屏幕外校正）：笔记本合上外接屏、拔掉副屏之后，
    /// 上次记的位置可能完全落在不存在的区域里。此时窗口"打开了"但用户永远看不到它——
    /// 程序像是启动失败，实际在屏幕外好好地跑着。
    ///
    /// `monitors` 按**主屏在前**排好（由平台层保证）。空数组表示拿不到屏幕信息，
    /// 此时原样返回：宁可保持原位置，也不凭猜测把窗口挪到别处。
    pub fn corrected(&self, monitors: &[Rect]) -> (Self, Vec<StateRepair>) {
        let mut w = *self;
        let mut rep = Vec::new();

        // ① 尺寸先自洽。NaN / 负数的宽度会让后面所有几何比较都变成 false，
        //    于是"看起来什么都没发生"，窗口却以 0 尺寸打开。
        let sane = w.width.is_finite() && w.height.is_finite();
        if !sane || w.width <= 0.0 || w.height <= 0.0 {
            rep.push(StateRepair {
                key: "window.size".to_string(),
                from: format!("{}x{}", w.width, w.height),
                to: format!("{}x{}", DEFAULT_SIZE.0, DEFAULT_SIZE.1),
            });
            w.width = DEFAULT_SIZE.0;
            w.height = DEFAULT_SIZE.1;
        }
        if w.width < MIN_SIZE.0 || w.height < MIN_SIZE.1 {
            let (nw, nh) = (w.width.max(MIN_SIZE.0), w.height.max(MIN_SIZE.1));
            rep.push(StateRepair {
                key: "window.size".to_string(),
                from: format!("{}x{}", w.width, w.height),
                to: format!("{nw}x{nh}"),
            });
            w.width = nw;
            w.height = nh;
        }

        // ② 拿不到屏幕信息就不猜。
        let Some(primary) = monitors.first() else {
            return (w, rep);
        };

        // ③ 比屏幕还大的窗口收进屏幕。不收的话用户看不到右/下边框，
        //    也就拖不动它——和"跑到屏幕外"是同一类问题。
        if w.width > primary.w || w.height > primary.h {
            let (nw, nh) = (w.width.min(primary.w), w.height.min(primary.h));
            rep.push(StateRepair {
                key: "window.size".to_string(),
                from: format!("{}x{}", w.width, w.height),
                to: format!("{nw}x{nh}"),
            });
            w.width = nw;
            w.height = nh;
        }

        // ④ 可见性：任意一块屏幕上露出足够大的一块就算可见。
        let mut best = (0.0_f64, 0.0_f64);
        for m in monitors {
            let i = w.rect().intersection(m);
            best = (best.0.max(i.0), best.1.max(i.1));
        }
        if best.0 >= MIN_VISIBLE.0 && best.1 >= MIN_VISIBLE.1 {
            return (w, rep);
        }

        // ⑤ 收进主屏居中。
        let (nx, ny) = primary.center((w.width, w.height));
        rep.push(StateRepair {
            key: "window.pos".to_string(),
            from: format!("{},{}", w.x, w.y),
            to: format!("{nx},{ny}"),
        });
        w.x = nx;
        w.y = ny;
        (w, rep)
    }
}

/// 一个存下来的会话。
///
/// M1 只存模块类别：真实会话要存左右两条路径，而双栏形态还没定型
/// （见 `docs/CONVENTIONS.md` · 两处落盘）。结构体而不是裸字符串，
/// 是为了将来加字段时旧文件的键不冲突。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSession {
    pub module: String,
    /// 会话类型（`folder` / `text`）。旧文件没有这一项，空串表示"按 module 推"。
    #[serde(default)]
    pub kind: String,
    /// 比较的两侧。**存下来是为了让恢复出来的会话有页面**——
    /// 只存 `module` 的话，恢复出来是一堆"在栈里、但界面上看不见"的会话。
    #[serde(default)]
    pub left: String,
    #[serde(default)]
    pub right: String,
    /// 上次的会话名。名字不参与身份，只用来在标签与树上显示。
    #[serde(default)]
    pub name: String,
}

impl Default for SavedSession {
    fn default() -> Self {
        Self {
            module: ModuleKind::Empty.key().to_string(),
            kind: String::new(),
            left: String::new(),
            right: String::new(),
            name: String::new(),
        }
    }
}

/// 一个视图的现场。
///
/// **只有列宽**。其余现场（排序键、展开集合、分栏比例、滚动位置、上次选中）
/// 等 R2 双栏定型再加——键名会随 UI 反复改，早定等于白定。
/// 通道已经建好，加字段只改这一个结构体。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    /// 列名 → 宽度（逻辑像素）。**按列名**，不按序号。
    pub columns: BTreeMap<String, f64>,
}

/// 界面现场（不属于哪一条会话的那部分）。
///
/// 归 `state` 不归 `config`：用户拖宽会话树时并不认为自己在"设默认值"，
/// 只是把这一块拉到他顺眼的位置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// 会话树宽度（逻辑像素）。用户拖过分隔线就是他的值，没拖过是默认值。
    pub tree_width: f64,
    /// 地址栏用过的路径（最近在前，最多 [`MAX_PATH_MRU`] 条）。
    ///
    /// 放在**全局**而不是每条会话：用户心里的"最近去过哪"是跨会话的一件事——
    /// 在会话 A 里量过 `D://Tools`，切到会话 B 还想从那个下拉里直接选。
    #[serde(default)]
    pub path_mru: Vec<String>,
}

/// 地址栏 MRU 的条数上限。
///
/// 20 条：再多下拉就要滚，而"最近 20 个目录"已经覆盖了绝大多数来回切的场景。
pub const MAX_PATH_MRU: usize = 20;

impl Default for UiState {
    fn default() -> Self {
        Self {
            tree_width: DEFAULT_TREE_WIDTH,
            path_mru: Vec::new(),
        }
    }
}

/// 整份 `state.json`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StateDoc {
    pub format: u32,
    pub window: WindowState,
    /// 界面现场：树宽这类"没有会话也存在的"东西。
    pub ui: UiState,
    /// 会话栈，由底到顶。空 = 停在主页。
    pub sessions: Vec<SavedSession>,
    /// 会话历史（用户保存）。条目自带两侧路径与时间，恢复后树上直接可用。
    #[serde(default)]
    pub history_saved: Vec<crate::session_store::SessionRecord>,
    /// 会话历史（自动保存）。
    #[serde(default)]
    pub history_auto: Vec<crate::session_store::SessionRecord>,
    /// 视图 id → 现场。
    pub views: BTreeMap<String, ViewState>,
}

impl Default for StateDoc {
    fn default() -> Self {
        Self {
            format: SUPPORTED_FORMAT,
            window: WindowState::default(),
            ui: UiState::default(),
            // 空栈 = 停在主页。首次运行本就该是主页，不该凭空造一个空会话出来。
            sessions: Vec::new(),
            history_saved: Vec::new(),
            history_auto: Vec::new(),
            views: BTreeMap::new(),
        }
    }
}

/// 一处被修正的项。
///
/// 与 config 的 `ClampRecord` 分开定义：那个的键是 `&'static str`（配置项是固定集合），
/// 这里要能装"列名"这种用户起的名字。
#[derive(Debug, Clone, PartialEq)]
pub struct StateRepair {
    pub key: String,
    pub from: String,
    pub to: String,
}

/// 解析失败的原因。
#[derive(Debug, Clone, PartialEq)]
pub enum StateError {
    /// JSON 不合法。
    Syntax(String),
    /// 文件版本高于本代码认识的版本。
    UnsupportedFormat(u32),
}

impl StateError {
    /// 统一归到 `PC-E003`（状态文件损坏）：三种结局对用户是同一件事——
    /// 现场没了，已留档。版本过高也算这一类，因为它同样不能被这份代码安全读取。
    pub fn err_code(&self, path: &str) -> ErrCode {
        ErrCode::StateCorrupt {
            path: path.to_string(),
        }
    }
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(e) => write!(f, "json: {e}"),
            Self::UnsupportedFormat(v) => {
                write!(f, "format {v} newer than supported {SUPPORTED_FORMAT}")
            }
        }
    }
}

/// 解析并夹取。
///
/// 返回 `(doc, repairs)`：解析成功但有些值越界时，仍然给出可用的 `doc`，
/// 同时如实报告改了哪些——静默修正比不修正更坏，用户会以为自己的设置"莫名其妙恢复了"。
pub fn parse(text: &str) -> Result<(StateDoc, Vec<StateRepair>), StateError> {
    let mut doc: StateDoc = serde_json::from_str(text).map_err(|e| {
        // 压平成一行：日志是按行 grep 的，多行错误会把一条记录撑成好几行（S3 踩过）。
        StateError::Syntax(one_line(&e.to_string()))
    })?;

    if doc.format > SUPPORTED_FORMAT {
        return Err(StateError::UnsupportedFormat(doc.format));
    }

    let mut repairs = doc.clamp();

    // format 1 → 2：旧历史记录里每条会话都存了一份规则快照，其 `ignore_eol` 是旧出厂值
    // false（config 迁移只改全局默认，改不到这些快照）；从历史打开旧会话时旧快照会盖掉
    // 新默认，同文 CRLF/LF 行又被整片判 Changed。这里一次性把旧快照翻成 true，
    // format 2 起不再改用户值。
    if doc.format < SUPPORTED_FORMAT {
        let mut flipped = 0usize;
        for rec in doc
            .history_saved
            .iter_mut()
            .chain(doc.history_auto.iter_mut())
        {
            if !rec.rules.text.ignore_eol {
                rec.rules.text.ignore_eol = true;
                flipped += 1;
            }
        }
        if flipped > 0 {
            repairs.push(StateRepair {
                key: "history.rules.text.ignore_eol".to_string(),
                from: format!("{flipped} records false"),
                to: format!("{flipped} records true"),
            });
        }
        doc.format = SUPPORTED_FORMAT;
    }

    Ok((doc, repairs))
}

/// 序列化。**键序稳定**（`BTreeMap` + `serde_json` 保序），
/// 这样"文件变了 = 现场变了"这个判据才成立，备份 diff 也不会全是噪音。
pub fn to_json(doc: &StateDoc) -> Result<String, String> {
    let mut s = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    s.push('\n');
    Ok(s)
}

fn one_line(s: &str) -> String {
    s.replace("\r\n", " | ").replace('\n', " | ")
}

impl StateDoc {
    /// 把越界项夹回合法范围，并报告改了哪些。
    pub fn clamp(&mut self) -> Vec<StateRepair> {
        let mut rep = Vec::new();

        // 树宽：非有限值 / 越界一律夹回范围。夹而不是丢——树宽有默认值，
        // 丢成 0 会让会话树按"零宽"渲染，用户以为树没了。
        {
            let (lo, hi) = TREE_WIDTH_RANGE;
            let w = self.ui.tree_width;
            let fixed = if !w.is_finite() { DEFAULT_TREE_WIDTH } else { w.clamp(lo, hi) };
            // 用 `!=` 而不是差值比较：`w` 是 NaN 时 `(fixed - w).abs() > 0.01` 也是 false，
            // 于是 NaN 会被原样留下——而 NaN 写进 JSON 会变成 null，下次读出来是 0。
            if fixed != w {
                rep.push(StateRepair {
                    key: "ui.tree_width".to_string(),
                    from: format!("{w}"),
                    to: format!("{fixed}"),
                });
                self.ui.tree_width = fixed;
            }
        }

        // 会话：只留最近的 MAX_SESSIONS 个。栈是"最近的在上"，
        // 所以要保的是**尾部**，从头部丢。
        if self.sessions.len() > MAX_SESSIONS {
            let drop = self.sessions.len() - MAX_SESSIONS;
            rep.push(StateRepair {
                key: "sessions".to_string(),
                from: format!("{} items", self.sessions.len()),
                to: format!("{MAX_SESSIONS} items (dropped {drop} oldest)"),
            });
            self.sessions.drain(..drop);
        }

        // 会话的模块名必须认识。不认识的丢掉而不是退回空态：
        // 退回空态会让用户看到一个自己没开过的会话，比少一个更困惑。
        let before = self.sessions.len();
        self.sessions
            .retain(|s| ModuleKind::from_key(&s.module).is_some());
        if self.sessions.len() != before {
            rep.push(StateRepair {
                key: "sessions".to_string(),
                from: format!("{before} items"),
                to: format!("{} items (dropped unknown module)", self.sessions.len()),
            });
        }

        // 视图条数。
        if self.views.len() > MAX_VIEWS {
            let keep: Vec<String> = self.views.keys().take(MAX_VIEWS).cloned().collect();
            rep.push(StateRepair {
                key: "views".to_string(),
                from: format!("{} views", self.views.len()),
                to: format!("{MAX_VIEWS} views"),
            });
            self.views.retain(|k, _| keep.iter().any(|x| x == k));
        }

        // 列宽：非有限值、非正数一律丢弃（列宽没有"默认列宽"可言，
        // 丢掉就让视图用自己的默认值）；其余夹进范围。
        for (view_id, view) in self.views.iter_mut() {
            let mut drop_keys = Vec::new();
            for (name, w) in view.columns.iter_mut() {
                if name.trim().is_empty() || !w.is_finite() || *w <= 0.0 {
                    drop_keys.push(name.clone());
                    continue;
                }
                let (lo, hi) = COLUMN_WIDTH_RANGE;
                if *w < lo || *w > hi {
                    let fixed = w.clamp(lo, hi);
                    rep.push(StateRepair {
                        key: format!("views.{view_id}.columns.{name}"),
                        from: format!("{w}"),
                        to: format!("{fixed}"),
                    });
                    *w = fixed;
                }
            }
            for k in drop_keys {
                // retain 里不能借用 columns 的可变引用，收集后统一删。
                if let Some(v) = view.columns.get(&k).copied() {
                    rep.push(StateRepair {
                        key: format!("views.{view_id}.columns.{k}"),
                        from: format!("{v}"),
                        to: "removed".to_string(),
                    });
                }
                view.columns.remove(&k);
            }
        }

        rep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primary() -> Rect {
        // 主屏 1920×1080，左上角 (0,0)。
        Rect::new(0.0, 0.0, 1920.0, 1080.0)
    }

    #[test]
    fn empty_text_is_a_syntax_error_not_a_default() {
        // 空文件不是"全新状态"：真正全新时文件根本不存在（`read` 返回 None）。
        // 把空文件当默认会让"文件被写坏成空"和"首次运行"混成一件事。
        let e = parse("").unwrap_err();
        assert!(matches!(e, StateError::Syntax(_)), "实际：{e:?}");
    }

    #[test]
    fn missing_keys_fall_back_to_defaults() {
        // 用户/别的版本删掉某些键，不该让整份现场失效。
        let (doc, _) = parse("{}").unwrap();
        assert_eq!(doc, StateDoc::default());
    }

    #[test]
    fn newer_format_is_refused() {
        let e = parse(r#"{"format": 99}"#).unwrap_err();
        assert_eq!(e, StateError::UnsupportedFormat(99));
    }

    #[test]
    fn round_trip_is_stable() {
        let mut doc = StateDoc::default();
        doc.sessions.push(SavedSession {
            module: "folder".to_string(),
            ..Default::default()
        });
        let mut v = ViewState::default();
        v.columns.insert("name".to_string(), 260.0);
        doc.views.insert("command_list".to_string(), v);

        let text = to_json(&doc).unwrap();
        let (again, repairs) = parse(&text).unwrap();
        assert!(repairs.is_empty(), "干净的文档不该有修正");
        assert_eq!(again, doc);
        // 第二次序列化必须逐字节相同——否则"文件变了=现场变了"就是假判据。
        assert_eq!(to_json(&again).unwrap(), text);
    }

    #[test]
    fn old_state_history_rules_migrate_ignore_eol_once() {
        // format 1 的旧历史快照：ignore_eol=false 要翻成 true 并留痕。
        let old = r#"{
            "format": 1,
            "history_saved": [{
                "kind": "TEXT", "left": "a", "right": "b", "description": "",
                "created_at": 1,
                "rules": { "text": { "ignore_eol": false } }
            }],
            "history_auto": [{
                "kind": "TEXT", "left": "c", "right": "d", "description": "",
                "created_at": 2,
                "rules": { "text": { "ignore_eol": false } }
            }]
        }"#;
        let (doc, repairs) = parse(old).unwrap();
        assert_eq!(doc.format, SUPPORTED_FORMAT);
        assert!(doc.history_saved[0].rules.text.ignore_eol, "旧保存记录要迁");
        assert!(doc.history_auto[0].rules.text.ignore_eol, "旧自动记录要迁");
        assert!(repairs.iter().any(|r| r.key == "history.rules.text.ignore_eol"));

        // format 2 起不再改用户值：显式关掉就保持 false。
        let new = r#"{
            "format": 2,
            "history_saved": [{
                "kind": "TEXT", "left": "a", "right": "b", "description": "",
                "created_at": 1,
                "rules": { "text": { "ignore_eol": false } }
            }]
        }"#;
        let (doc, repairs) = parse(new).unwrap();
        assert!(!doc.history_saved[0].rules.text.ignore_eol, "新版本用户显式关闭不许改");
        assert!(repairs.is_empty());
    }

    #[test]
    fn unknown_module_is_dropped_not_turned_into_empty() {
        let mut doc = StateDoc::default();
        doc.sessions.push(SavedSession {
            module: "folder".to_string(),
            ..Default::default()
        });
        doc.sessions.push(SavedSession {
            module: "nonsense".to_string(),
            ..Default::default()
        });
        let rep = doc.clamp();
        assert_eq!(doc.sessions.len(), 1);
        assert_eq!(doc.sessions[0].module, "folder", "认得的那条要留着");
        assert!(!rep.is_empty(), "丢弃必须留痕");
    }

    #[test]
    fn sessions_keep_the_recent_end() {
        let mut doc = StateDoc::default();
        for i in 0..(MAX_SESSIONS + 5) {
            doc.sessions.push(SavedSession {
                module: if i == MAX_SESSIONS + 4 {
                    "text".to_string()
                } else {
                    "empty".to_string()
                },
                ..Default::default()
            });
        }
        doc.clamp();
        assert_eq!(doc.sessions.len(), MAX_SESSIONS);
        // 栈顶（最近用的）必须留下。
        assert_eq!(doc.sessions.last().unwrap().module, "text");
    }

    #[test]
    fn zero_or_negative_size_falls_back_to_default() {
        let mut w = WindowState::default();
        w.width = 0.0;
        w.height = -10.0;
        let (fixed, rep) = w.corrected(&[primary()]);
        assert_eq!((fixed.width, fixed.height), DEFAULT_SIZE);
        assert!(!rep.is_empty());
    }

    #[test]
    fn nan_size_does_not_disable_geometry() {
        // NaN 参与的所有比较都是 false，若不显式拦住，
        // 校正逻辑会"什么都没改"，窗口以 NaN 尺寸打开。
        let mut w = WindowState::default();
        w.width = f64::NAN;
        let (fixed, _) = w.corrected(&[primary()]);
        assert!(fixed.width.is_finite());
    }

    #[test]
    fn tiny_size_is_lifted_to_minimum() {
        let mut w = WindowState::default();
        w.width = 100.0;
        w.height = 80.0;
        let (fixed, _) = w.corrected(&[primary()]);
        assert_eq!((fixed.width, fixed.height), MIN_SIZE);
    }

    #[test]
    fn on_screen_window_is_left_alone() {
        let w = WindowState {
            x: 200.0,
            y: 140.0,
            ..WindowState::default()
        };
        let (fixed, rep) = w.corrected(&[primary()]);
        assert_eq!(fixed, w, "在屏幕里就不该动它");
        assert!(rep.is_empty());
    }

    #[test]
    fn window_off_all_monitors_is_recentered() {
        let w = WindowState {
            x: 50_000.0,
            y: 50_000.0,
            ..WindowState::default()
        };
        let (fixed, rep) = w.corrected(&[primary()]);
        let (ex, ey) = primary().center(w.size());
        assert_eq!((fixed.x, fixed.y), (ex, ey));
        assert!(!rep.is_empty(), "挪了窗口必须留痕");
    }

    #[test]
    fn barely_visible_window_counts_as_lost() {
        // 只露出 10 像素宽的窗口，用户抓不回来。
        let w = WindowState {
            x: 1910.0,
            y: 300.0,
            ..WindowState::default()
        };
        let (fixed, _) = w.corrected(&[primary()]);
        assert_ne!(fixed.x, 1910.0, "10 像素可见不算可见");
    }

    #[test]
    fn mostly_visible_window_is_kept() {
        // 右边被挡掉一部分但标题栏露着——用户的正常摆法，不该被动。
        let w = WindowState {
            x: 1500.0,
            y: 300.0,
            ..WindowState::default()
        };
        let (fixed, rep) = w.corrected(&[primary()]);
        assert_eq!(fixed.x, 1500.0);
        assert!(rep.is_empty());
    }

    #[test]
    fn second_monitor_counts_as_visible() {
        // 副屏在主屏右边：窗口在主屏外但落在副屏内，必须保留。
        let second = Rect::new(1920.0, 0.0, 1280.0, 1024.0);
        let w = WindowState {
            x: 2200.0,
            y: 200.0,
            ..WindowState::default()
        };
        let (fixed, rep) = w.corrected(&[primary(), second]);
        assert_eq!(fixed.x, 2200.0, "副屏上的窗口不该被拉回主屏");
        assert!(rep.is_empty());
    }

    #[test]
    fn oversized_window_is_shrunk_to_screen() {
        let mut w = WindowState::default();
        w.width = 4000.0;
        w.height = 3000.0;
        let (fixed, _) = w.corrected(&[primary()]);
        assert!(fixed.width <= primary().w);
        assert!(fixed.height <= primary().h);
    }

    #[test]
    fn no_monitor_info_means_no_guessing() {
        let w = WindowState {
            x: 50_000.0,
            y: 50_000.0,
            ..WindowState::default()
        };
        let (fixed, rep) = w.corrected(&[]);
        assert_eq!(fixed.x, 50_000.0, "拿不到屏幕信息时不该凭猜挪窗口");
        assert!(rep.is_empty());
    }

    #[test]
    fn tree_width_is_clamped_not_dropped() {
        // 手改出来的 0 或巨大值要夹回范围；正常值不许动。
        let mut doc = StateDoc::default();
        doc.ui.tree_width = 0.0;
        let rep = doc.clamp();
        assert_eq!(doc.ui.tree_width, TREE_WIDTH_RANGE.0);
        assert!(rep.iter().any(|r| r.key == "ui.tree_width"), "要报告修正过");

        doc.ui.tree_width = 300.0;
        assert!(
            !doc.clamp().iter().any(|r| r.key == "ui.tree_width"),
            "合法宽度不该被改"
        );
        assert_eq!(doc.ui.tree_width, 300.0);

        doc.ui.tree_width = f64::NAN;
        doc.clamp();
        assert_eq!(doc.ui.tree_width, DEFAULT_TREE_WIDTH, "非有限值回到默认");
    }

    #[test]
    fn column_width_out_of_range_is_clamped() {
        let mut doc = StateDoc::default();
        let mut v = ViewState::default();
        v.columns.insert("name".to_string(), 10_000.0);
        v.columns.insert("size".to_string(), -5.0);
        doc.views.insert("command_list".to_string(), v);
        let rep = doc.clamp();

        let cols = &doc.views["command_list"].columns;
        assert_eq!(cols["name"], COLUMN_WIDTH_RANGE.1, "过宽要夹回上限");
        assert!(!cols.contains_key("size"), "负宽无意义，直接丢");
        assert_eq!(rep.len(), 2, "两处修正都要报告");
    }

    #[test]
    fn column_named_by_string_survives_column_reorder() {
        // 这条是"按列名不按序号"的核心：列顺序变了，宽度仍跟着同名的列走。
        let mut doc = StateDoc::default();
        let mut v = ViewState::default();
        v.columns.insert("name".to_string(), 260.0);
        doc.views.insert("command_list".to_string(), v);

        let text = to_json(&doc).unwrap();
        let (loaded, _) = parse(&text).unwrap();
        assert_eq!(
            loaded.views["command_list"].columns["name"], 260.0,
            "宽度必须绑在列名上"
        );
    }
}
