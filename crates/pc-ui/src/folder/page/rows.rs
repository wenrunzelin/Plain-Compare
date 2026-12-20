//! **比较页行模型与页级辅助**（自 compare.rs/model.rs 拆出，E7）：`ProjectBatch`/`PROJECT_BATCH`、
//! 会话类型映射、会话名自动生成与清洗。行视图构造在 `view/rows.rs`。

use super::*;

/// `FlatRow` → 一行视图模型。
///
/// **格式化在这里做，不在 core**：core 不认"千分位"和"本地时间"，
/// 那是显示口径，换语言/换区域就要变。
/// 一批投影结果。`counts` 只出现在**最后一批**——它是第二遍 O(n) 遍历，
/// 压在第一批前面会拖慢"先看到"。
pub(crate) struct ProjectBatch {
    pub(crate) rows: Vec<crate::table::RowVM>,
    pub(crate) counts: Option<pc_core::Counts>,
    /// 这是**本次投影的第一批** → 落地时替掉旧表（不是追加）。
    ///
    /// 由后台按"有没有发过"标，而不是由前台按"rows 空不空"猜：
    /// 展开/折叠时旧行还在，猜法必然猜错（见 `push_rows` 的说明）。
    pub(crate) first: bool,
    /// 本次投影发起时是否正处于内容校验中（供视图 V-03 判断"未校验"行标记；
    /// 树/投影层只如实携带，不读盘、不改判定）。
    pub(crate) verifying: bool,
}

/// 每批推多少行进视图。
///
/// **一万。** 这不是"性能数字"，是**责任边界**：
///
/// - 磁盘侧的耗时（读目录、算 CRC/MD5、比大文件）取决于用户的磁盘、目录结构和档位选择，
///   软件管不了。那些成本由**进度条**如实交代，用户看得见"正在扫描 N 个目录 / M 个条目"。
/// - UI 侧的成本是软件自己的责任，所以要做到**不成为瓶颈**：每批一万行，
///   一批的构造与重绘都在几十毫秒量级，不会出现"卡住不动"的观感。
///
/// 为什么不是十万：大目录不只是**文件个数多**，还常有**单个巨大的文件**，
/// 读一个大文件的时间可以是几万个小文件的指数倍。把批次压小，
/// UI 就不会在磁盘已经很慢的时候再叠一层自己的停顿。
///
/// 为什么不是一千：一般目录会推好几批，表格一格一格地长，反而像卡。
pub(crate) const PROJECT_BATCH: usize = 10_000;

/// 地址栏 MRU 下拉的卡片宽度。
///
/// 一处算式、两处用（锚点按它反推左缘，卡片按它定宽）：分开写必然漂，
/// 表现是"卡片右缘与框右缘差半个字"。
pub(crate) fn mru_card_w(small: f32) -> f32 {
    small * 26.0
}

/// 模块类型 → 存储里的会话类型。
pub(crate) fn kind2kind(kind: ModuleKind) -> pc_core::SessionKind {
    match kind {
        ModuleKind::Text => pc_core::SessionKind::Text,
        _ => pc_core::SessionKind::Folder,
    }
}

/// 存储里的会话类型 → 模块类型。
pub(crate) fn kind2module(kind: pc_core::SessionKind) -> ModuleKind {
    match kind {
        pc_core::SessionKind::Text => ModuleKind::Text,
        pc_core::SessionKind::Folder => ModuleKind::Folder,
    }
}

/// 自动生成会话名：**左侧路径的最后一段**，不带路径。
///
/// 规则在旧栈里特意纠正过：不是"左 ⇄ 右"，也不是整条路径。
/// 理由很实际——树上一行放不下路径，而"左 ⇄ 右"在一侧名字很长时看不出在比什么；
/// 用户选的第一样东西才是他心里的"这次比较"。
/// 左侧为空时才退到右侧（先选右边的情况确实存在）。
pub(crate) fn auto_name(left: &str, right: &str) -> String {
    let base = |p: &str| {
        p.trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let l = base(left);
    if !l.is_empty() {
        return l;
    }
    let r = base(right);
    if !r.is_empty() {
        return r;
    }
    String::new()
}

/// 会话名的清洗：用户编辑过的名字要过这一道。
///
/// 为什么要管：会话名会进标题栏、标签、树、`state.json`。带控制字符或路径分隔符的名字
/// 轻则把显示搞乱，重则在落盘/恢复时被当成结构的一部分（注入式 bug 的典型入口）。
///
/// 规则：
/// - 去掉控制字符与换行/制表；
/// - 去掉 Windows 文件名非法字符 `< > : " / \ | ? *`（会话名将来可能被当成文件名用）；
/// - 首尾空白去掉；中间连续空白压成一个；
/// - 超过 64 个字符截断（标签与标题都放不下更长的）；
/// - 清完是空的 → 交回自动生成的名字，**不许出现空标签**。
pub(crate) fn sanitize_name(raw: &str, left: &str, right: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.chars() {
        let bad = ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
        if bad {
            continue;
        }
        if ch == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(ch);
        if out.chars().count() >= 64 {
            break;
        }
    }
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        auto_name(left, right)
    } else {
        trimmed
    }
}
