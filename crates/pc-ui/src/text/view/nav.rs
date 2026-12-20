//! **导航模块**（E2）：导航条数据 + 点击定位 + `F7` / `Shift+F7` 跳段。
//!
//! 口径（视图契约 §五之三、§九）：
//! - `bands()` 在**对齐侧**按需算，`Aligner` 没有缓存；本模块只保留**当前这一版**
//!   （同一 `rev`、同一尺寸）的一份 `NavData`——和主窗口持有当前这一版的 `ViewSlice` 同理。
//!   `rev` 变 / 窗口尺寸变就丢掉重取 → **每 `rev` 至多调一次 `bands()`**（`Nav::fetches()` 计数可验）；
//! - **滚动不取**（滚动不改段）；
//! - 点击导航条：按比例换算成**对齐行下标** → 交给总控定位（上下留 3 行，顶/底就停）；
//! - 不分块（超大文件下一步再说）；
//! - 导航条**不表示 `minor`**（次要差异只在主窗口行内标记与单行框可见）。

use pc_core::text::align::Aligner;
use pc_core::text::contract::Band;
use pc_core::theme::{NavRoles, Role};

use super::window::row_at_fraction;

// ------------------------------------------------------------ 配色（视图不发明颜色）

/// 段的类别 → **配色角色**：角色表由**控制器门面**给（`PageSession::nav_roles`），
/// 视图只做"类别 → 角色"的选择，不写死具体角色、更不写具体色值。
///
/// `0` 改动 → `roles.changed`；`1` 仅第 0 栏 → `roles.left_only`；`2` 仅第 1 栏 →
/// `roles.right_only`。逻辑段（`bands`）可以混合类型，着色用 `parts`（按实际类型分段）。
pub const fn band_role(class: u8, roles: &NavRoles) -> Role {
    match class {
        1 => roles.left_only,
        2 => roles.right_only,
        _ => roles.changed,
    }
}

/// 一次取用的导航数据：总行数 + 逻辑差异段（`F7`/段计数）+ 着色块（按实际类型分段）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NavData {
    pub total: usize,
    /// 逻辑差异段（极大连续差异串、升序不重叠）：`F7`/当前段框与状态栏 `差异段` 同口径。
    pub bands: Vec<Band>,
    /// 着色块（同类型连续块、升序不重叠）：导航条按它逐块着色。
    pub parts: Vec<Band>,
}

impl NavData {
    /// 某一行属于哪个**着色块**（`0` 有改动 / `1` 仅第 0 栏 / `2` 仅第 1 栏）；
    /// 不在任何差异块里（相同行、或只在次要不重要差异里）→ `None`。块升序不重叠，二分。
    pub fn class_at(&self, row: usize) -> Option<u8> {
        let i = self.parts.partition_point(|b| b.to <= row);
        let b = self.parts.get(i)?;
        (row >= b.from && row < b.to).then_some(b.class)
    }
}

/// 从 `cur` 起找下一段（`forward`）或上一段；**到头绕回**。
/// 返回 `(段下标, 目标行 = 段首 from, 是否绕回)`；没有段 → `None`。
///
/// 语义与旧 `step_group_from` 一致：正向取第一个 `from > cur` 的段，没有就绕回第一段；
/// 反向取最后一个 `from < cur` 的段，没有就绕回最后一段。
pub fn step_band(bands: &[Band], cur: usize, forward: bool) -> Option<(usize, usize, bool)> {
    let n = bands.len();
    if n == 0 {
        return None;
    }
    if forward {
        match bands.iter().position(|b| b.from > cur) {
            Some(i) => Some((i, bands[i].from, false)),
            None => Some((0, bands[0].from, true)),
        }
    } else {
        match bands.iter().rposition(|b| b.from < cur) {
            Some(i) => Some((i, bands[i].from, false)),
            None => Some((n - 1, bands[n - 1].from, true)),
        }
    }
}

/// 导航条点击：`frac` ∈ [0, 1]（点击处占整条的比例）→ 对齐行下标（0..total）。
pub fn click_row(total: usize, frac: f32) -> usize {
    row_at_fraction(total, frac)
}

/// 导航数据持有器（总控的私有字段）：只保留当前 `(rev, size)` 的一份，变了就换。
#[derive(Debug, Default)]
pub struct Nav {
    rev_seen: u64,
    size_seen: usize,
    data: Option<NavData>,
    fetches: u64,
}

impl Nav {
    pub fn new() -> Self {
        Self::default()
    }

    /// 同步：`rev` 或 `size` 变了（或还没有）才调一次 `bands()` / `band_parts()`；否则复用本版。
    /// 返回是否真的取了。
    pub fn sync(&mut self, a: &Aligner, size: usize) -> bool {
        let rev = a.rev();
        if self.data.is_some() && rev == self.rev_seen && size == self.size_seen {
            return false;
        }
        self.data = Some(NavData {
            total: a.count_rows(),
            bands: a.bands(),
            parts: a.band_parts(),
        });
        self.rev_seen = rev;
        self.size_seen = size;
        self.fetches = self.fetches.saturating_add(1);
        true
    }

    pub fn data(&self) -> Option<&NavData> {
        self.data.as_ref()
    }

    /// 诊断：一共调了几次 `Aligner::bands()`（判据"每 rev ≤ 1 次"靠它验）。
    pub fn fetches(&self) -> u64 {
        self.fetches
    }

    /// 作废（换表 / 外部重载后新 `Aligner` 的 `rev` 可能从 1 重起，光比 `rev` 认不出来）。
    pub fn invalidate(&mut self) {
        self.data = None;
    }
}
