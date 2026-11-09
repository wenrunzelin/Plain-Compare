//! 会话存储（core，**纯数据**）。
//!
//! 两份列表分开维护，不是一张表加标记：
//!
//! | 列表 | 谁写 | 树上位置 |
//! |---|---|---|
//! | 用户保存 | 用户主动「保存会话」 | 「用户保存」根下 |
//! | 自动保存 | 程序每次比较自动记 | 「自动保存」根下，按时间分组 |
//!
//! 本模块**不碰磁盘**：序列化、损坏恢复（改名 `.corrupt`）归 S18；
//! 也不碰时间库：`now` 与本地时区偏移都由调用方给（core 不依赖平台）。
//!
//! 规则全部照旧栈 `Sessions.pas` 移植，出处写在各函数上——那些规则是被真实
//! 使用磨出来的，别按直觉"简化"。

/// 一天的秒数。分组按**自然日**算，不是"距今 24 小时"。
const DAY: i64 = 86_400;

/// 会话类型：文件夹比较 / 文本比较。
///
/// 它参与会话身份：同一对路径，一个是文件一个是目录，那是两个会话。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionKind {
    #[serde(rename = "FOLDER")]
    Folder,
    #[serde(rename = "TEXT")]
    Text,
}

impl SessionKind {
    /// 落盘用的键。大小写与旧栈一致（`FOLDER` / `TEXT`），将来读旧文件不用转换。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Folder => "FOLDER",
            Self::Text => "TEXT",
        }
    }

    /// 从落盘键还原。**不认识的一律当文件夹**（旧栈同口径）：
    /// 新版本写出的类型让旧版本读到，退化成"能打开就行"，而不是整条记录丢掉。
    pub fn from_key(key: &str) -> Self {
        if key.eq_ignore_ascii_case("TEXT") {
            Self::Text
        } else {
            Self::Folder
        }
    }
}

/// 一条会话记录。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionRecord {
    pub kind: SessionKind,
    #[serde(default)]
    pub name: String,
    pub left: String,
    pub right: String,
    /// 备注。M2 只留位置，会话编辑窗那一档才用。
    pub description: String,
    /// **创建 / 保存时间**：新建会话、或用户点「保存」把它落进用户保存列表的那一刻。
    ///
    /// 只回答"这条会话是什么时候来的"。**不再兼任"最近用到什么时候"** ——
    /// 那个问题归 `last_used_at`。两者分开，最近会话的排序才不会被
    /// "上次保存是什么时候"带偏（2026-11-09 搭档实报的 bug 就出在这里）。
    pub created_at: i64,
    /// **最后使用时间**。主页「最近会话」、树上"自动保存"的时间分组都读它。
    ///
    /// 与 `created_at`（创建 / 保存时间）**分开存**：一个字段兼两种含义时，
    /// 谁排在前面取决于"上次保存是什么时候"，越常用的会话越可能沉底
    ///（2026-11-09 搭档实报：`Tools` 三天前保存，被当天比过的 5 条挤出最近会话）。
    ///
    /// `0` = 老版本写出的记录没有这个字段，读的时候回退到 `created_at`
    ///（`last_used()`）。**不在 `serde` 里塞默认等于 `created_at`**：那要求反序列化
    /// 时能看见兄弟字段，写起来比一个访问器复杂，还容易在别处漏掉。
    #[serde(default)]
    pub last_used_at: i64,
    /// 这条会话自己的比较/过滤规则（**快照式继承**：新建时从全局默认拷一份，此后互不影响）。
    ///
    /// `serde(default)` 不是省略：旧 `state.json` 里的记录没有这个字段，读出来应该是
    /// 出厂值，而不是整条记录读失败（那样用户的历史会全丢）。
    #[serde(default)]
    pub rules: crate::SessionRules,
    /// 这条会话的工具栏**藏起来了**（「视图 → 工具栏」按会话记住）。
    ///
    /// 放记录里而不是全局配置：藏工具栏是"我想多两行表格"，跟这条会话比什么有关，
    /// 不是"我以后都不想看见工具栏"。`serde(default)` = 老记录读出来是"显示"。
    #[serde(default)]
    pub toolbar_hidden: bool,
}

impl SessionRecord {
    /// 最后使用时间；老记录没有这个字段（`0`）时回退到创建时间。
    ///
    /// **所有"最近 / 分组 / 排序"都走这里，不要直接读字段**：
    /// 直接读 `last_used_at` 会让升级后的第一次启动把所有会话都排到 1970 年。
    pub fn last_used(&self) -> i64 {
        if self.last_used_at > 0 {
            self.last_used_at
        } else {
            self.created_at
        }
    }
}

/// 规范化路径：去首尾空白 + 去掉尾部分隔符。
///
/// `D:\A` 与 `D:\A\` 是同一个目录，不规范化就会攒出一堆重复会话。
/// 长度 1 时保留原样：根目录 `\` 或 `/` 不能削成空串。
pub fn norm_path(s: &str) -> String {
    let mut out = s.trim().to_string();
    while out.chars().count() > 1 && (out.ends_with('\\') || out.ends_with('/')) {
        out.pop();
    }
    out
}

/// 两条记录是不是**同一个会话**：类型 + 规范化后的左右路径，大小写不敏感。
///
/// ⚠ **名字不参与身份**（旧栈 2026-10-19 确认）：自动保存的名字是「左名 ⇄ 右名」，
/// 两个不同机器上的 `Tools` 会撞名，必须各自留一条。
pub fn same_session(rec: &SessionRecord, kind: SessionKind, left: &str, right: &str) -> bool {
    rec.kind == kind
        && norm_path(&rec.left).eq_ignore_ascii_case(&norm_path(left))
        && norm_path(&rec.right).eq_ignore_ascii_case(&norm_path(right))
}

/// 自动保存的时间分组下标：`0=今天 1=昨天 2..=6=N 天前 7=超过 6 天前`。
///
/// `tz_offset_secs` 是本地时区相对 UTC 的偏移（东八区 = 28800）。
/// 为什么不让 core 自己取时区：core 不依赖平台，时钟与时区都从外面进来。
/// 为什么要偏移而不是直接除 UTC 天数：东八区早上 7 点属于"今天"，
/// 按 UTC 算还是"昨天"，分组会差一天。
///
/// 未来时间（时钟回拨、跨机同步）一律算今天：`days <= 0 → 0`。
pub fn time_group(created_at: i64, now: i64, tz_offset_secs: i32) -> u8 {
    let offset = tz_offset_secs as i64;
    let day_of = |t: i64| (t.saturating_add(offset)).div_euclid(DAY);
    let days = day_of(now) - day_of(created_at);
    match days {
        d if d <= 0 => 0,
        1 => 1,
        2..=6 => days as u8,
        _ => 7,
    }
}

/// 「另存为」的名称自增：`名字` → `名字（1）`，`名字（3）` → `名字（4）`。
///
/// 全角 `（）` 与半角 `()` 都认，输出统一用全角（旧栈口径，界面里看着一致）。
/// 括号里不是纯数字（`草稿（终版）`）→ 当普通名字，追加「（1）」。
/// 前缀为空（名字就是 `（1）`）→ 不动括号里的数，直接追加，避免把名字改成 `（2）`
/// 这种看不出原本叫什么的结果。
pub fn copy_name(name: &str) -> String {
    let s = name.trim();
    let close = if s.ends_with('）') {
        Some('）')
    } else if s.ends_with(')') {
        Some(')')
    } else {
        None
    };

    if let Some(close) = close {
        let open = if close == '）' { '（' } else { '(' };
        let head: Vec<char> = s.chars().collect();
        // 从右往左找最近的左括号，且它不能是第一个字符（前缀不能为空）。
        if let Some(pos) = head
            .iter()
            .enumerate()
            .rev()
            .skip(1)
            .find(|(_, c)| **c == open)
            .map(|(i, _)| i)
        {
            if pos > 0 {
                let inner: String = head[pos + 1..head.len() - 1].iter().collect();
                if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
                    let prefix: String = head[..pos].iter().collect();
                    let n: u64 = inner.parse().unwrap_or(0);
                    return format!("{prefix}（{}）", n + 1);
                }
            }
        }
    }
    format!("{s}（1）")
}

/// 两份列表的容器。
///
/// **不实现 `Clone`**：它代表"用户手里的会话历史"，复制一份出去就会出现
/// 两个各改一半的副本，最后写盘谁覆盖谁说不清。要读就借。
#[derive(Debug, Default)]
pub struct SessionStore {
    saved: Vec<SessionRecord>,
    auto: Vec<SessionRecord>,
}

impl SessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 从两份列表重建（启动时从 `state.json` 读回来用）。
    pub fn from_parts(saved: Vec<SessionRecord>, auto: Vec<SessionRecord>) -> Self {
        Self { saved, auto }
    }

    pub fn saved(&self) -> &[SessionRecord] {
        &self.saved
    }

    pub fn auto(&self) -> &[SessionRecord] {
        &self.auto
    }

    pub fn saved_count(&self) -> usize {
        self.saved.len()
    }

    pub fn auto_count(&self) -> usize {
        self.auto.len()
    }

    pub fn saved_at(&self, index: usize) -> Option<&SessionRecord> {
        self.saved.get(index)
    }

    pub fn auto_at(&self, index: usize) -> Option<&SessionRecord> {
        self.auto.get(index)
    }

    /// 用户保存：**直接追加**。
    ///
    /// 与自动保存不同，这里不去重：用户明确说"把这一对目录存下来"，
    /// 哪怕和已有那条路径相同，也是他要的第二份（可能准备改成别的规则）。
    pub fn add_saved(&mut self, rec: SessionRecord) -> usize {
        self.saved.push(rec);
        self.saved.len() - 1
    }

    /// 自动保存：**同一路径对只留一条**，就地刷新使用时间。
    ///
    /// 旧栈踩过的坑：以前"打开一次追加一条"，于是昨天用过的会话今天再用，
    /// 会多出一条今天的、昨天那条还留着——同一个会话出现在两个日期下，
    /// 用户没法判断点哪个。现在的口径：
    /// - 同一路径对再次使用 → 就地刷新 `last_used_at`（分组随之挪到今天），不新增；
    /// - **`created_at` 保留第一次进来的时间**：它回答"这条会话哪来的"，
    ///   不该被"又用了一次"改写成今天（2026-11-09 与 `last_used_at` 拆开）；
    /// - 顺手清掉历史遗留的同键重复项（老版本可能已经写进多条）；
    /// - **位置保持原位**：跨天分组已经让它靠前，再挪数组顺序只会让列表跳。
    ///
    /// 返回值是这条记录**更新之后**的下标：清重复会让下标前移，
    /// 调用方拿着旧下标去选中就会选到旁边那条。
    pub fn add_auto(&mut self, rec: SessionRecord) -> usize {
        let mut at: Option<usize> = None;
        let mut born: Option<i64> = None;
        let mut kept: Vec<SessionRecord> = Vec::with_capacity(self.auto.len());
        for old in self.auto.drain(..) {
            if same_session(&old, rec.kind, &rec.left, &rec.right) {
                // 第一条同键项的位置就是"它原来站的位置"（用保留条数表示）。
                if at.is_none() {
                    at = Some(kept.len());
                    born = Some(old.created_at);
                }
                continue;
            }
            kept.push(old);
        }
        self.auto = kept;
        let index = at.unwrap_or(self.auto.len());
        let mut rec = rec;
        if let Some(born) = born {
            rec.created_at = born;
        }
        self.auto.insert(index, rec);
        index
    }

    /// 找同一会话在自动保存里的位置。
    pub fn find_auto(&self, kind: SessionKind, left: &str, right: &str) -> Option<usize> {
        self.auto
            .iter()
            .position(|r| same_session(r, kind, left, right))
    }

    /// 找同一会话在用户保存里的位置。
    ///
    /// 「保存过的不再进自动保存」这条判据要用它：先问"用户是不是已经留过这一条"，
    /// 再决定要不要往历史里记。
    pub fn find_saved(&self, kind: SessionKind, left: &str, right: &str) -> Option<usize> {
        self.saved
            .iter()
            .position(|r| same_session(r, kind, left, right))
    }

    /// 这条会话记录里存的工具栏显隐。`None` = 历史里没有这一条。
    pub fn toolbar_hidden_of(
        &self,
        kind: SessionKind,
        left: &str,
        right: &str,
    ) -> Option<bool> {
        if let Some(i) = self.find_saved(kind, left, right) {
            return Some(self.saved[i].toolbar_hidden);
        }
        self.find_auto(kind, left, right)
            .map(|i| self.auto[i].toolbar_hidden)
    }

    /// 改一条会话记录上的**视图状态**（工具栏显隐这类"跟着这条会话走"的东西）。
    ///
    /// 返回是否改到了。改不到不是错：会话可能还没进历史（刚开、还没 `remember`），
    /// 运行期状态本来就在 `Doc` 上，落不下记录只影响"下次打开时的初始值"。
    pub fn set_toolbar_hidden(
        &mut self,
        kind: SessionKind,
        left: &str,
        right: &str,
        hidden: bool,
    ) -> bool {
        if let Some(i) = self.find_saved(kind, left, right) {
            self.saved[i].toolbar_hidden = hidden;
            return true;
        }
        if let Some(i) = self.find_auto(kind, left, right) {
            self.auto[i].toolbar_hidden = hidden;
            return true;
        }
        false
    }

    /// 打开一个已存在的会话 = 用过它 → 把**使用时间**刷到 `now`。
    ///
    /// **两类都刷**（2026-11-09 修）：以前只刷自动保存，用户保存的那类
    /// `created_at` 就永远停在"保存那一刻"。于是主页「最近会话」按时间排时，
    /// 常用的那条（如 `Tools`，三天前保存的）永远排在今天用过的几条后面，
    /// 名额一满就被挤出名单——用户自己留下的入口消失了。
    ///
    /// 现在写的是**独立字段** `last_used_at`：`created_at`（哪来的）不再被改写。
    ///
    /// ⚠ **不新增**：两边都找不到返回 `false`、什么都不做。
    /// ⚠ 调用方必须在**路径校验之前**调它：U 盘拔了打不开的会话也要刷新时间，
    /// 否则它永远沉在"超过 6 天前"，点几次都找不到（旧栈 `MainForm.pas:3164`）。
    pub fn touch_used(&mut self, kind: SessionKind, left: &str, right: &str, now: i64) -> bool {
        if let Some(i) = self.find_saved(kind, left, right) {
            self.saved[i].last_used_at = now;
            return true;
        }
        match self.find_auto(kind, left, right) {
            Some(i) => {
                self.auto[i].last_used_at = now;
                true
            }
            None => false,
        }
    }

    /// 老记录补 `last_used_at`：`0` 的按 `created_at` 填上。返回补了几条。
    ///
    /// 在**读盘之后、界面第一次画之前**调一次（启动同步）。不补也能跑 ——
    /// `last_used()` 会回退 —— 但列表按 `last_used_at` 排序时，一半 `0` 一半有值
    /// 会排得很难看；补上之后字段本身就自洽了，下次写盘也带着值。
    pub fn fill_missing_last_used(&mut self) -> usize {
        let mut n = 0;
        for rec in self.saved.iter_mut().chain(self.auto.iter_mut()) {
            if rec.last_used_at == 0 {
                rec.last_used_at = rec.created_at;
                n += 1;
            }
        }
        n
    }

    pub fn remove_saved(&mut self, index: usize) -> Option<SessionRecord> {
        if index < self.saved.len() {
            Some(self.saved.remove(index))
        } else {
            None
        }
    }

    pub fn remove_auto(&mut self, index: usize) -> Option<SessionRecord> {
        if index < self.auto.len() {
            Some(self.auto.remove(index))
        } else {
            None
        }
    }

    pub fn rename_saved(&mut self, index: usize, name: &str) -> bool {
        match self.saved.get_mut(index) {
            Some(rec) => {
                rec.name = name.to_string();
                true
            }
            None => false,
        }
    }

    pub fn rename_auto(&mut self, index: usize, name: &str) -> bool {
        match self.auto.get_mut(index) {
            Some(rec) => {
                rec.name = name.to_string();
                true
            }
            None => false,
        }
    }

    /// 整条替换（会话编辑窗改完之后回写）。
    pub fn update_saved(&mut self, index: usize, rec: SessionRecord) -> bool {
        match self.saved.get_mut(index) {
            Some(slot) => {
                *slot = rec;
                true
            }
            None => false,
        }
    }

    /// 把一条自动保存"钉"成用户保存（`另存为`）。
    ///
    /// 从自动列表里摘掉、追加到用户列表——留着两份的话，同一条会话会在树上
    /// 出现两次，用户点哪个都对。
    pub fn move_auto_to_saved(&mut self, index: usize, name: String) -> Option<usize> {
        if index >= self.auto.len() {
            return None;
        }
        let mut rec = self.auto.remove(index);
        if !name.is_empty() {
            rec.name = name;
        }
        Some(self.add_saved(rec))
    }

    /// 按时间分组统计每组的条数（树上"空组不显示"的依据）。
    ///
    /// 返回 8 个数：下标即分组号。一条自动会话都没有时全是 0 ——
    /// 那种情况下 UI 连「自动保存」根都不该画。
    pub fn auto_group_counts(&self, now: i64, tz_offset_secs: i32) -> [usize; 8] {
        let mut counts = [0usize; 8];
        for rec in &self.auto {
            // 分组看**最后使用**，不看创建：树上"今天"指的是"今天用过"。
            counts[time_group(rec.last_used(), now, tz_offset_secs) as usize] += 1;
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    // ⚠ 这里不能用 `use super::*` 之外的 glob 导入别的 crate 的名字，
    // 但本文件没有 `use gpui`，所以 `super::*` 是安全的。
    use super::*;

    /// 东八区偏移，测试里固定用（真实偏移由平台给）。
    const TZ: i32 = 8 * 3600;

    fn rec(kind: SessionKind, name: &str, left: &str, right: &str, at: i64) -> SessionRecord {
        SessionRecord {
            toolbar_hidden: false,
            kind,
            name: name.to_string(),
            left: left.to_string(),
            right: right.to_string(),
            description: String::new(),
            created_at: at,
            last_used_at: at,
            rules: crate::SessionRules::default(),
        }
    }

    /// 取"某天的第 0 秒"（东八区口径），让测试读起来像日期而不是数字。
    fn day_start(day_index: i64) -> i64 {
        day_index * DAY - TZ as i64
    }

    #[test]
    fn kind_keys_roundtrip() {
        for k in [SessionKind::Folder, SessionKind::Text] {
            assert_eq!(SessionKind::from_key(k.key()), k);
        }
        // 大小写不敏感；不认识的退化成文件夹。
        assert_eq!(SessionKind::from_key("text"), SessionKind::Text);
        assert_eq!(SessionKind::from_key("nonsense"), SessionKind::Folder);
    }

    #[test]
    fn time_group_boundaries() {
        let now = day_start(100) + 3600; // 第 100 天 01:00
        assert_eq!(time_group(now, now, TZ), 0, "此刻 = 今天");
        assert_eq!(time_group(day_start(99), now, TZ), 1, "昨天");
        for n in 2..=6 {
            assert_eq!(time_group(day_start(100 - n), now, TZ), n as u8, "{n} 天前");
        }
        assert_eq!(time_group(day_start(93), now, TZ), 7, "7 天前 = 超过 6 天");
        // 未来时间（时钟回拨）算今天，不能算出负数。
        assert_eq!(time_group(day_start(101), now, TZ), 0);
    }

    #[test]
    fn grouping_uses_local_day_not_utc_day() {
        // 东八区 07:00 = UTC 前一天 23:00。按 UTC 算会掉进"昨天"，那就不对了。
        let at_7am = day_start(100) + 7 * 3600;
        let now = day_start(100) + 9 * 3600;
        assert_eq!(time_group(at_7am, now, TZ), 0);
        // 同一个时刻按 UTC 分组会差一天——这正是不传 UTC 天数的理由。
        assert_eq!(time_group(at_7am, now, 0), 1);
    }

    #[test]
    fn identity_ignores_case_and_trailing_separator() {
        let a = rec(SessionKind::Folder, "a", r"D:\Work", r"E:\Work", 0);
        assert!(same_session(
            &a,
            SessionKind::Folder,
            r"d:\work",
            r"e:\work\"
        ));
        assert!(same_session(
            &a,
            SessionKind::Folder,
            r"D:\Work\\",
            r"E:\Work/"
        ));
    }

    #[test]
    fn identity_ignores_name_but_not_kind() {
        // 名字不参与身份：两个不同机器上的 Tools 都叫同一个名字也得各留一条。
        let a = rec(
            SessionKind::Folder,
            "Tools ⇄ Tools",
            r"D:\A\Tools",
            r"E:\B\Tools",
            0,
        );
        let b = rec(
            SessionKind::Folder,
            "别的名字",
            r"D:\A\Tools",
            r"E:\B\Tools",
            5,
        );
        assert!(same_session(&a, b.kind, &b.left, &b.right));
        // 类型参与身份：同一对路径，一个是文件夹比较、一个是文本比较，是两条。
        assert!(!same_session(&a, SessionKind::Text, &b.left, &b.right));
    }

    #[test]
    fn root_path_is_not_trimmed_to_empty() {
        assert_eq!(norm_path(r"\"), r"\");
        assert_eq!(norm_path("/"), "/");
        assert_eq!(norm_path(r"  D:\A\  "), r"D:\A");
    }

    /// 工具栏显隐是**会话自己的视图状态**：改它只动那一条，不碰别的、不新建。
    ///
    /// 这条替的是"UI 里点一下看着变了"那种验收：真正要守的是
    /// - 只改命中那一条（别的会话不受影响）；
    /// - 命中不了返回 `false` 而不是 panic（会话可能还没进历史）。
    #[test]
    fn set_toolbar_hidden_touches_only_that_record() {
        let mut s = SessionStore::from_parts(
            vec![],
            vec![
                rec(SessionKind::Folder, "a", "d:/a", "e:/a", 10),
                rec(SessionKind::Folder, "b", "d:/b", "e:/b", 20),
            ],
        );
        assert!(s.set_toolbar_hidden(SessionKind::Folder, "d:/a", "e:/a", true));
        assert!(s.auto()[0].toolbar_hidden, "命中的那条改到了");
        assert!(!s.auto()[1].toolbar_hidden, "别的会话不受影响");
        assert_eq!(s.auto_count(), 2, "不该新增记录");

        // 改不存在的会话：返回 false，不 panic（可能还没进历史）。
        assert!(!s.set_toolbar_hidden(SessionKind::Folder, "d:/x", "e:/x", true));
    }

    #[test]
    fn add_auto_updates_in_place_instead_of_appending() {
        let mut store = SessionStore::new();
        let t0 = day_start(90);
        store.add_auto(rec(SessionKind::Folder, "a", r"D:\A", r"E:\A", t0));
        assert_eq!(store.auto_count(), 1);

        let t1 = day_start(100);
        let hit = store.add_auto(rec(SessionKind::Folder, "a2", r"d:\a\ ", r"e:\a", t1));
        assert_eq!(hit, 0, "同一路径对应当就地更新");
        assert_eq!(store.auto_count(), 1, "不该新增第二条");
        assert_eq!(store.auto_at(0).unwrap().last_used(), t1, "使用时间要更新");
        assert_eq!(
            store.auto_at(0).unwrap().created_at,
            t0,
            "创建时间不该被'又用了一次'改写"
        );
        assert_eq!(store.auto_at(0).unwrap().name, "a2", "名字跟着更新");
    }

    #[test]
    fn yesterday_used_today_moves_to_today_group() {
        let mut store = SessionStore::new();
        let yesterday = day_start(99);
        store.add_auto(rec(SessionKind::Folder, "a", r"D:\A", r"E:\A", yesterday));
        let now = day_start(100) + 3600;
        assert_eq!(store.auto_group_counts(now, TZ)[1], 1);

        store.touch_used(SessionKind::Folder, r"D:\A", r"E:\A", now);
        let counts = store.auto_group_counts(now, TZ);
        assert_eq!(counts[0], 1, "用过之后应当出现在今天");
        assert_eq!(counts[1], 0, "昨天那组不能还留着");
    }

    /// **用户保存的也要刷新**（2026-11-09 修）：主页「最近会话」按这个时间排，
    /// 不刷新就等于"常用的会话按保存时间排"，名额一满就被挤掉。
    #[test]
    fn touch_used_refreshes_a_saved_session_too() {
        let mut store = SessionStore::new();
        store.add_saved(rec(SessionKind::Folder, "s", r"D:\S", r"E:\S", 0));

        assert!(store.touch_used(SessionKind::Folder, r"D:\S", r"E:\S", 999));

        let r = store.saved_at(0).unwrap();
        assert_eq!(r.last_used(), 999, "使用时间要刷");
        assert_eq!(r.created_at, 0, "保存时间不动 —— 两个字段各管一件事");
        assert_eq!(store.auto_count(), 0, "刷新时间不等于往自动保存里抄一份");
    }

    /// 老记录没有 `last_used_at`（`0`）：排序回退到创建时间，启动同步再补上。
    #[test]
    fn old_records_fall_back_to_created_at() {
        let mut store = SessionStore::new();
        store.auto.push(SessionRecord {
            last_used_at: 0,
            ..rec(SessionKind::Folder, "a", r"D:\A", r"E:\A", 1234)
        });
        assert_eq!(store.auto_at(0).unwrap().last_used(), 1234, "回退到创建时间");

        assert_eq!(store.fill_missing_last_used(), 1);
        assert_eq!(store.auto_at(0).unwrap().last_used_at, 1234, "补上后就自洽了");
        assert_eq!(store.fill_missing_last_used(), 0, "补过的不用再补");
    }

    #[test]
    fn touch_does_nothing_for_unknown_session() {
        let mut store = SessionStore::new();
        store.add_saved(rec(SessionKind::Folder, "s", r"D:\S", r"E:\S", 0));
        assert!(!store.touch_used(SessionKind::Folder, r"D:\X", r"E:\X", 999));
        assert_eq!(store.saved_at(0).map(|r| r.created_at), Some(0), "没找到就别动");
    }

    #[test]
    fn legacy_duplicates_collapse_to_one() {
        let mut store = SessionStore::new();
        // 模拟老版本写出的三条同键记录。
        for at in [day_start(97), day_start(98), day_start(99)] {
            store
                .auto
                .push(rec(SessionKind::Folder, "a", r"D:\A", r"E:\A", at));
        }
        let now = day_start(100);
        store.add_auto(rec(SessionKind::Folder, "a", r"D:\A", r"E:\A", now));
        assert_eq!(store.auto_count(), 1, "历史重复项要收敛成一条");
        assert_eq!(store.auto_at(0).unwrap().last_used(), now, "按最近一次使用");
        assert_eq!(
            store.auto_at(0).unwrap().created_at,
            day_start(97),
            "创建时间取最早那条，不被新记录覆盖"
        );
    }

    #[test]
    fn different_path_or_kind_creates_new_entry() {
        let mut store = SessionStore::new();
        store.add_auto(rec(SessionKind::Folder, "a", r"D:\A", r"E:\A", 0));
        store.add_auto(rec(SessionKind::Folder, "b", r"D:\A", r"E:\B", 0));
        store.add_auto(rec(SessionKind::Text, "c", r"D:\A", r"E:\A", 0));
        assert_eq!(store.auto_count(), 3);
    }

    #[test]
    fn move_auto_to_saved_takes_it_out_of_auto() {
        let mut store = SessionStore::new();
        store.add_auto(rec(SessionKind::Folder, "auto", r"D:\A", r"E:\A", 0));
        let idx = store
            .move_auto_to_saved(0, "保存的名字".to_string())
            .unwrap();
        assert_eq!(store.auto_count(), 0, "自动列表里不能留一份");
        assert_eq!(store.saved_count(), 1);
        assert_eq!(store.saved_at(idx).unwrap().name, "保存的名字");
        assert!(store.move_auto_to_saved(5, String::new()).is_none());
    }

    #[test]
    fn copy_name_appends_or_increments() {
        assert_eq!(copy_name("草稿"), "草稿（1）");
        assert_eq!(copy_name("草稿（1）"), "草稿（2）");
        assert_eq!(copy_name("草稿（9）"), "草稿（10）");
        // 半角括号也认，输出统一全角。
        assert_eq!(copy_name("草稿(3)"), "草稿（4）");
        // 括号里不是纯数字 → 当普通名字。
        assert_eq!(copy_name("草稿（终版）"), "草稿（终版）（1）");
        // 名字本身就是括号 → 前缀为空，不动里面的数字，直接追加。
        assert_eq!(copy_name("（1）"), "（1）（1）");
        assert_eq!(copy_name("  草稿  "), "草稿（1）");
    }

    #[test]
    fn group_counts_are_all_zero_without_auto_sessions() {
        let store = SessionStore::new();
        assert_eq!(store.auto_group_counts(0, TZ), [0usize; 8]);
    }
}
