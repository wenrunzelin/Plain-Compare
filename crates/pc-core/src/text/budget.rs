//! 内存预算：**能不能开这个文本会话**，以及开不了时给哪两条出路。
//!
//! ## 为什么要它
//!
//! "1 GB 可写 / 1–10 GB 只读"这种固定阈值是**产品线**，不是内存线：
//!
//! - 可写会话的内存与**文件大小成正比**（乘一个系数，见下），1 GB 的文件在不同
//!   表示下要 4.5 GB 或 1.15 GB —— 阈值写死就必然有一边是错的；
//! - 只读会话的内存与文件大小**无关**（驻留 4 块 + 游标 + 毛刺池，几十 MB），
//!   所以"10 GB 以上拒绝"在内存上站不住（拒的理由是扫描时间，不是内存）。
//!
//! 所以这里不写死文件大小，只做**记账**：
//!
//! ```text
//! 预算 B = 可支配比例 × (min(可用物理, 提交余量) − 预留)
//! 已用   = Σ 每个已开会话的记账
//! 开新的 = 已用 + 本次记账 ≤ B
//! ```
//!
//! 超了就**拒绝**并给两条出路：关掉某个会话，或改用"只读"打开。
//!
//! ## 系数是**入参**，不是常量
//!
//! 报告里的 4.5 是"一行一个 `String`"那个表示的实测系数；换成紧凑表示（单字符
//! 缓冲 + 行首偏移表）后是 1.15~1.3；若可写也走窗口化，会掉到接近 0。
//!
//! 所以系数放在 [`Budget::writable_permille`] 里当参数：**优化落地时改一个数，
//! 判据不用动**。判据只验行为（超了拒、给两条出路、关掉一个就能开），不验阈值数字。

/// 会话按什么方式打开。**这才是真正的分档**（不是文件大小）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// 只读：窗口化读，内存与文件大小无关。
    ReadOnly,
    /// 可写：全文要能改，内存与文件大小成正比。
    Writable,
}

/// 一次"想开"的请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub mode: OpenMode,
    /// 文件字节数（只读也要，用于日志与扫描时间估计；不参与记账）。
    pub bytes: u64,
}

impl Request {
    pub const fn read_only(bytes: u64) -> Self {
        Self {
            mode: OpenMode::ReadOnly,
            bytes,
        }
    }

    pub const fn writable(bytes: u64) -> Self {
        Self {
            mode: OpenMode::Writable,
            bytes,
        }
    }
}

/// 系统内存的两个数（字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemFacts {
    /// 可用物理内存（`ullAvailPhys`）。
    pub avail_phys: u64,
    /// 提交上限余量（`ullAvailPageFile` = commit limit − committed）。
    ///
    /// 只看物理内存是不够的：Windows 在内存压力下会先换页、再拒绝提交，
    /// 所以两个数取小才是"今天真能借到多少"。
    pub commit_headroom: u64,
}

impl MemFacts {
    /// 两个数取小。任何一个为 0（查不到）时按另一个算；都为 0 则返回 0。
    pub fn usable(&self) -> u64 {
        match (self.avail_phys, self.commit_headroom) {
            (0, c) => c,
            (a, 0) => a,
            (a, c) => a.min(c),
        }
    }
}

/// 为什么开不了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReason {
    /// 已用 + 本次 > 预算。
    OverBudget { used: u64, need: u64, budget: u64 },
    /// 查不到系统内存（`MemFacts` 全是 0）。只读可以按保守上限放行，可写不行。
    UnknownMemory,
}

/// 开不了时给用户的**两条出路**（界面按这个渲染按钮/提示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WayOut {
    /// 关掉某个已开的会话（腾出记账）。
    CloseSomeSession,
    /// 改用"只读"打开（内存几十分之一）。
    OpenReadOnly,
}

/// 结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny {
        reason: DenyReason,
        ways: &'static [WayOut],
    },
}

impl Decision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Decision::Allow)
    }
}

/// 预算规则。**所有数字都在这里，且都是入参**（可被配置覆盖、可被实测校准）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// 给系统留的反应空间（字节）。低内存时 Windows 会疯狂换页，
    /// 不留这一块，程序自己会先卡死。
    pub reserve: u64,
    /// 可支配比例（百分比）。留三成给"估算错了"和别的程序。
    pub share_pct: u64,
    /// 可写会话的系数（千分比）：`4.5×` = 4500。
    ///
    /// - `4500`：一行一个 `String`（当前表示，实测口径见施工计划）
    /// - `1300`：紧凑表示（单字符缓冲 + 行首偏移表）
    /// - 趋近 `0`：可写也窗口化（只剩改过的内容）
    pub writable_permille: u64,
    /// 只读会话的固定记账（字节）。
    ///
    /// 组成：驻留 4 块 × 5 MB = 20 MB + 游标/毛刺池/扫描网格 < 2 MB
    /// + 折行缓存（只折视口）几十 KB + 余量。**待实测校准**：
    /// 打开一个 1 GB 只读文件，量 RSS 增量，反推这一项。
    pub readonly_fixed: u64,
    /// 查不到内存时的保守上限（字节）：只读会话最多用它，可写一律拒绝。
    pub unknown_cap: u64,
}

impl Default for Budget {
    fn default() -> Self {
        const MB: u64 = 1024 * 1024;
        Self {
            reserve: 1024 * MB,
            share_pct: 60,
            // 当前表示（一行一个 String）。紧凑表示落地后改 1300。
            writable_permille: 4500,
            readonly_fixed: 48 * MB,
            unknown_cap: 48 * MB,
        }
    }
}

impl Budget {
    /// 今天能支配多少字节。
    pub fn available(&self, facts: MemFacts) -> u64 {
        let usable = facts.usable();
        usable
            .saturating_sub(self.reserve)
            .saturating_mul(self.share_pct)
            / 100
    }

    /// 一次请求该记多少账。
    pub fn cost(&self, req: Request) -> u64 {
        match req.mode {
            OpenMode::ReadOnly => self.readonly_fixed,
            OpenMode::Writable => req
                .bytes
                .saturating_mul(self.writable_permille)
                .saturating_div(1000),
        }
    }

    /// 已开会话的记账之和。
    pub fn used(&self, sessions: &[Request]) -> u64 {
        sessions.iter().map(|r| self.cost(*r)).sum()
    }

    /// 一次读进内存的上限：`min(意愿值, 预算允许的量)`。
    ///
    /// **为什么不是直接用 `want`**：`whole_load_mb` 是"愿意一次读多少"，
    /// 不是"每台机器都读得动"。同一份配置在 8 GB 机器上能整篇、在 4 GB 机器上
    /// 就该退成按块——配置只写一个数，实际载入量按机器算，才不会"只在小机器上出事"。
    ///
    /// 预算允许的量 = `available × 1000 ÷ writable_permille`（即"这份内存能装多少
    /// 原始字节"）。查不到内存（`usable() == 0`）时按 [`Budget::unknown_cap`] 收口：
    /// 不知道就别赌，与 [`Budget::check`] 对未知内存的态度一致。
    pub fn whole_load_cap(&self, facts: MemFacts, want: u64) -> u64 {
        self.whole_load_cap_sides(facts, want, 1)
    }

    /// 同 [`Budget::whole_load_cap`]，但按**同时进内存的文件数**分账。
    ///
    /// 文本比较一页永远是两个文件一起进内存（`whole_load_mb` 是**单侧**上限），
    /// 不除 `sides` 的话，两侧各放行一次等于实际用量是预算的两倍——
    /// 8 GB 上两侧各 128 MB 要 1.3 GB，正好把 1.5 GB 预算吃干，再来一个会话就换页。
    pub fn whole_load_cap_sides(&self, facts: MemFacts, want: u64, sides: u64) -> u64 {
        let n = sides.max(1);
        if facts.usable() == 0 {
            return want.min(self.unknown_cap / n);
        }
        let by_mem = self
            .available(facts)
            .saturating_mul(1000)
            .saturating_div(self.writable_permille.max(1))
            / n;
        want.min(by_mem)
    }

    /// 能不能再开一个。超了给两条出路。
    pub fn check(&self, facts: MemFacts, sessions: &[Request], next: Request) -> Decision {
        self.check_used(facts, self.used(sessions), next)
    }

    /// 同 [`Budget::check`]，但"已用"直接给一个数。
    ///
    /// 为什么要这个入口：**跨会话的总账**不该逼调用方把别的会话的 `Request` 全存下来
    /// 再交出来——那些会话各有各的页面状态，凑一份列表就是第二份账。会话那边只需要
    /// 问"我这一页占多少"，这里只需要"已经占了多少"。
    ///
    /// 诊断口（`--diag-used-mb`）也走它：判据要造"已经开着两个大会话"的现场，
    /// 但不能真去开两个（那要两份 128 MB 的夹具，还没有能开第二个会话的诊断口）。
    pub fn check_used(&self, facts: MemFacts, used: u64, next: Request) -> Decision {
        // 查不到内存：只读按保守上限放行，可写拒绝（不知道就别赌）。
        if facts.usable() == 0 {
            return match next.mode {
                OpenMode::ReadOnly if self.readonly_fixed <= self.unknown_cap => Decision::Allow,
                _ => Decision::Deny {
                    reason: DenyReason::UnknownMemory,
                    ways: &[WayOut::CloseSomeSession],
                },
            };
        }
        let budget = self.available(facts);
        let need = self.cost(next);
        if used.saturating_add(need) <= budget {
            Decision::Allow
        } else {
            Decision::Deny {
                reason: DenyReason::OverBudget {
                    used,
                    need,
                    budget,
                },
                ways: &[WayOut::CloseSomeSession, WayOut::OpenReadOnly],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;

    fn facts(gb_avail: u64, gb_commit: u64) -> MemFacts {
        MemFacts {
            avail_phys: gb_avail * GB,
            commit_headroom: gb_commit * GB,
        }
    }

    /// 预算 = 60% × (min(物理, 提交余量) − 1 GB)。
    ///
    /// 16 GB 空闲 / 10 GB 提交余量 → 取 10 → (10−1)×60% = 5.4 GB。
    #[test]
    fn available_is_sixty_percent_of_min_minus_reserve() {
        let b = Budget::default();
        let got = b.available(facts(16, 10));
        assert_eq!(got, 54 * GB / 10, "应当是 5.4 GB");
        // 提交余量更紧时，按它算
        assert_eq!(b.available(facts(32, 5)), 24 * GB / 10);
        // 不够预留 → 0，不是负数
        assert_eq!(b.available(facts(1, 1)), 0);
    }

    /// 载入上限取 `min(意愿值, 预算算出的量)`——**同一份配置在大小机器上给不同的量**。
    #[test]
    fn whole_load_cap_follows_memory_not_config() {
        let b = Budget::default(); // 4500‰
        let want = 128 * MB;

        // 32 GB / 8 GB 空机：算出来都大于 128 MB → 按意愿值放行
        assert_eq!(b.whole_load_cap(facts(32, 30), want), want);
        assert_eq!(b.whole_load_cap(facts(4, 5), want), want);

        // 4 GB 机器（可用 1.5 GB）：预算 (1.5−1)×60% = 0.3 GB → 约 68 MB
        let tight = MemFacts {
            avail_phys: 1536 * MB,
            commit_headroom: 2 * GB,
        };
        let got = b.whole_load_cap(tight, want);
        assert!(
            (66 * MB..=70 * MB).contains(&got),
            "4 GB 档应当降到 ~68 MB，实际 {got}"
        );

        // 查不到内存：按 unknown_cap 收口，不按意愿值赌
        assert_eq!(b.whole_load_cap(facts(0, 0), want), b.unknown_cap);
    }

    /// 两侧一起进内存时，每侧上限是预算的一半（文本比较恒为两侧）。
    #[test]
    fn whole_load_cap_halves_when_two_sides_load_together() {
        let b = Budget::default();
        let want = 128 * MB;

        // 8 GB 档：预算 1.8 GB / 4.5 / 2 ≈ 204 MB → 128 的意愿仍放得下
        assert_eq!(b.whole_load_cap_sides(facts(4, 5), want, 2), want);

        // 4 GB 档（可用 1.5 GB）：68 MB / 2 ≈ 34 MB
        let tight = MemFacts {
            avail_phys: 1536 * MB,
            commit_headroom: 2 * GB,
        };
        let got = b.whole_load_cap_sides(tight, want, 2);
        assert!(
            (33 * MB..=35 * MB).contains(&got),
            "两侧各要 128 时，4 GB 档单侧应降到 ~34 MB，实际 {got}"
        );

        // 查不到内存：48 MB 分两半，每侧 24 MB
        assert_eq!(
            b.whole_load_cap_sides(facts(0, 0), want, 2),
            b.unknown_cap / 2
        );
    }

    /// 两个 1 GB 可写：按当前表示（4.5×）超预算，按紧凑表示（1.3×）放得下。
    ///
    /// 这条就是"阈值数字会被优化否掉、但结构不会"的证明。
    #[test]
    fn writable_ceiling_moves_with_the_representation() {
        let fat = Budget::default(); // 4500‰
        let slim = Budget {
            writable_permille: 1300,
            ..Budget::default()
        };
        let f = facts(16, 10); // 预算 5.4 GB
        let one = Request::writable(GB);

        // 当前表示 4.5×：一个 1 GB 记 4.5 GB —— 勉强放得下（余量只剩 0.9 GB）
        assert!(fat.check(f, &[], one).is_allow(), "一个 1 GB 可写刚好挤得进");
        // 两个 9 GB > 5.4 GB → 第二个被拒
        assert!(!fat.check(f, &[one], one).is_allow());
        // 紧凑表示 1.3×：一个记 1.3 GB，两个 2.6 GB，四个 5.2 GB 都还有余量
        assert!(slim.check(f, &[], one).is_allow());
        assert!(slim.check(f, &[one], one).is_allow());
        assert!(
            slim.check(f, &[one, one, one], one).is_allow(),
            "紧凑表示下四个 1 GB 可写仍放得下"
        );
        assert!(
            !slim.check(f, &[one, one, one, one], one).is_allow(),
            "五个就 6.5 GB，超了"
        );
    }

    /// 只读与文件大小无关：100 GB 的只读文件照样放行。
    #[test]
    fn read_only_ignores_file_size() {
        let b = Budget::default();
        let f = facts(16, 10);
        assert!(b.check(f, &[], Request::read_only(100 * GB)).is_allow());
        // 十个只读会话也只是 480 MB
        let many: Vec<Request> = (0..10).map(|_| Request::read_only(GB)).collect();
        assert!(b.check(f, &many, Request::read_only(GB)).is_allow());
    }

    /// 拒绝时要给两条出路，且带上算账的三个数（界面不用自己再算）。
    #[test]
    fn deny_carries_numbers_and_two_ways_out() {
        let b = Budget::default();
        let f = facts(16, 10);
        let big = Request::writable(2 * GB);
        match b.check(f, &[big], big) {
            Decision::Deny { reason, ways } => {
                match reason {
                    DenyReason::OverBudget {
                        used,
                        need,
                        budget,
                    } => {
                        assert_eq!(used, 9 * GB, "一个 2 GB 可写按 4.5× 记 9 GB");
                        assert_eq!(need, 9 * GB);
                        assert_eq!(budget, 54 * GB / 10);
                    }
                    other => panic!("原因不对：{other:?}"),
                }
                assert_eq!(ways, &[WayOut::CloseSomeSession, WayOut::OpenReadOnly]);
            }
            Decision::Allow => panic!("9+9 GB 不可能放得下 5.4 GB"),
        }
    }

    /// 关掉一个会话之后能打开（"关掉某个会话"这条出路真的管用）。
    #[test]
    fn closing_a_session_makes_room() {
        let b = Budget::default();
        let f = facts(16, 10);
        // 500 MB 一个，按 4.5× 记 2.25 GB
        let a = Request::writable(500 * MB);
        let c = Request::writable(500 * MB);
        assert!(b.check(f, &[a], c).is_allow(), "两个 500MB = 4.5 GB ≤ 5.4 GB");
        let d = Request::writable(500 * MB);
        // 三个 = 6.75 GB，超了
        assert!(!b.check(f, &[a, c], d).is_allow(), "三个 500MB 应当放不下");
        // 关掉一个 → 又能开
        assert!(b.check(f, &[a], d).is_allow(), "关掉一个就该腾出地方");
    }

    /// 查不到内存：只读按保守上限放行，可写一律拒。
    ///
    /// "不知道就别赌"——可写会话赌错的后果是崩溃，只读赌错的后果是换页。
    #[test]
    fn unknown_memory_allows_read_only_only() {
        let b = Budget::default();
        let unknown = MemFacts {
            avail_phys: 0,
            commit_headroom: 0,
        };
        assert!(b.check(unknown, &[], Request::read_only(9 * GB)).is_allow());
        match b.check(unknown, &[], Request::writable(MB)) {
            Decision::Deny { reason, .. } => assert_eq!(reason, DenyReason::UnknownMemory),
            _ => panic!("查不到内存时不许开可写"),
        }
    }

    /// 只读的固定记账要覆盖"4 块驻留 + 余量"：小于 40 MB 就说明算漏了。
    #[test]
    fn readonly_fixed_covers_four_resident_blocks() {
        let b = Budget::default();
        assert!(b.readonly_fixed >= 40 * MB, "4 块 × 5MB 是 20MB，还要留余量");
        assert_eq!(b.cost(Request::read_only(9 * GB)), b.readonly_fixed);
    }
}
