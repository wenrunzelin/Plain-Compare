//! **查找模块**（E5a：文本页查找）。
//!
//! 口径（2026-12-15 定）：
//! - 一次提交 → `Aligner::Find(side, y, pat)`：**当前块整块扫描**（单遍扫对齐表；
//!   格有槽位取例外表字、否则取快照字）；结果可能很多、很多行都不在当前这一窗里；
//! - **命中表全留**（不砍成"只在窗里的"——否则窗外的命中永远找不着，查找就白做了）；
//! - **渲染层只画落在当前窗里的命中**（窗外画不着）；"第 i / 共 n 个"用整份命中表算；
//! - 定位某个命中：**在已取的窗口内** → 不换窗；不在镜头里才把镜头滚到它，已在镜头里不动；
//!   **在窗口外** → 先 `window.reveal`（换一窗：起点 = 命中前 3 行、`want` 不变）再设光标/选区；
//! - 命中表带 **`rev`**：编辑 / `mark_version` 后行下标与列偏移会漂 → 旧命中表**作废**
//!   （清高亮、不再拿旧下标去对新表）；查询本身留着，用户按"下一个/上一个"时重跑一次 `Find`；
//! - 视图不存全文副本。
//!
//! ⚠ **与文件夹页查找彻底分开**（2026-12-15 搭档定）：**不抽共享的查找界面/接口模块**——
//! 文件夹页的查找条留在 `compare.rs` 自己那套（按名字/路径过滤）；文本页这套在接渲染层时
//! **复制**界面壳（输入框 / 命中高亮样式 / 快捷键 / 上一个下一个流程），**不共享界面、不共享实现**。
//!
//! 这里只放**文本页**的数据与查询（纯函数）；"跑 Find、定位、作废"的调度在总控（`mod.rs`）。

/// 一条命中：某一行里的若干段（**字节区间** `[start, end)`，落在该格 `text` 上；一行可有多处）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub row: usize,
    /// 行内命中区间（字节偏移，按 start 升序）。
    pub cols: Vec<(usize, usize)>,
}

/// 查找态（查找框开着 / 结果有效期间）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindState {
    /// 哪一栏（名字 0/1）。
    pub side: usize,
    /// 块号（整篇 = 1；将来跨块另议）。
    pub block: u32,
    /// 查询串。
    pub pat: String,
    /// **整块的全部命中**（按行升序、行内按列升序）。
    pub hits: Vec<Hit>,
    /// 当前定位到第几个（0 起，`hits[cur]`；空命中表时为 0）。
    pub cur: usize,
    /// 命中表对应的对齐表版本（`rev` 变了就作废 → `hits` 清空、`pat` 留着可重查）。
    pub rev: u64,
}

impl FindState {
    pub fn count(&self) -> usize {
        self.hits.len()
    }

    pub fn current(&self) -> Option<&Hit> {
        self.hits.get(self.cur)
    }

    /// **落在当前这一窗**（`base..base+len`）里的命中：渲染层**只画这些**（窗外画不着）。
    pub fn hits_in_window<'a>(
        &'a self,
        base: usize,
        len: usize,
    ) -> impl Iterator<Item = &'a Hit> + 'a {
        let end = base.saturating_add(len);
        self.hits.iter().filter(move |h| h.row >= base && h.row < end)
    }

    /// 某一行里的命中区间（渲染这一行时查它；这行没命中 → `None`）。
    pub fn hit_cols(&self, row: usize) -> Option<&[(usize, usize)]> {
        let i = self.hits.partition_point(|h| h.row < row);
        let h = self.hits.get(i)?;
        (h.row == row).then_some(h.cols.as_slice())
    }
}

/// 查找模块的持有器（总控私有字段）：只保一份查找态。
#[derive(Debug, Default)]
pub(super) struct Find {
    state: Option<FindState>,
}

impl Find {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> Option<&FindState> {
        self.state.as_ref()
    }

    pub fn state_mut(&mut self) -> Option<&mut FindState> {
        self.state.as_mut()
    }

    pub fn set_state(&mut self, st: FindState) {
        self.state = Some(st);
    }

    /// 关掉查找（清空查找态）。
    pub fn close(&mut self) {
        self.state = None;
    }

    /// `rev` 变了（编辑 / 重配 / 重载）→ 旧命中表作废（清高亮）；**查询留着**，
    /// 下次"下一个/上一个"用 `(side, pat)` 重跑一次 `Find`。
    pub fn invalidate_if_rev(&mut self, rev: u64) {
        if let Some(st) = &mut self.state {
            if st.rev != rev {
                st.hits.clear();
                st.cur = 0;
                st.rev = rev;
            }
        }
    }
}
