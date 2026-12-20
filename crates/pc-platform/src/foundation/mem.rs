//! 系统内存实况：**可用物理** 与 **提交余量**（机制层，不做判断）。
//!
//! 判断"能不能开这个会话"在 `pc_core::budget`；这里只回答"今天能借到多少"。
//!
//! ## 为什么两个数都要
//!
//! - `ullAvailPhys`（可用物理内存）看着直观，但程序要的是**提交**（commit）：
//!   物理不够时 Windows 会换页，换页顶不住时才拒绝提交。
//! - `ullAvailPageFile` 就是"提交上限余量"（commit limit − committed），
//!   它才是"再借这么多会不会直接被拒"的那个数。
//!
//! 两个都拿、取小，才是安全的口径（`pc_core::budget::MemFacts::usable`）。
//!
//! ## 为什么**每次打开文件时**问
//!
//! 启动那一刻是空闲峰值（用户可能刚关掉一堆程序），拿它定下阈值，后面几个小时都
//! 按这个放行，就等于按"最乐观的过去"赌"最不确定的现在"。所以调用方每开一个
//! 文本会话就问一次。
//!
//! ## 查不到怎么办
//!
//! 返回两个 0。`budget` 见到 0 会**拒绝可写、放行只读**（不知道就别赌：
//! 可写赌错是崩溃，只读赌错只是换页）。

use pc_core::budget::MemFacts;

/// 读一次系统内存实况。失败（或非 Windows）返回全 0。
pub fn facts() -> MemFacts {
    // 诊断口注入：判据验"预算降级"时把小机器档位喂进来，走的是同一条判断。
    if let Some(avail) = crate::diag::get().avail_bytes {
        return MemFacts {
            avail_phys: avail,
            commit_headroom: avail,
        };
    }
    #[cfg(windows)]
    {
        if let Some((avail_phys, avail_page_file)) = win::query() {
            return MemFacts {
                avail_phys,
                commit_headroom: avail_page_file,
            };
        }
    }
    MemFacts {
        avail_phys: 0,
        commit_headroom: 0,
    }
}

#[cfg(windows)]
mod win {
    /// `MEMORYSTATUSEX`（winbase.h）。字段顺序与类型必须一丝不差：
    /// `dwLength` 传错，函数直接返回 0，表现是"永远查不到内存"。
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }

    pub(super) fn query() -> Option<(u64, u64)> {
        let mut m = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            ..Default::default()
        };
        // SAFETY: 结构体大小按 API 要求填好，指针指向栈上有效内存。
        let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
        (ok != 0).then_some((m.avail_phys, m.avail_page_file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_core::budget::{Budget, Request};

    /// 拿到的数要么是 0（查不到），要么在合理区间内——不许是垃圾值。
    ///
    /// 这台机器的物理内存是 32 GB，所以 `avail_phys` 落在这个范围就说明结构体布局对。
    #[test]
    fn facts_are_sane_or_zero() {
        let f = facts();
        if f.avail_phys != 0 {
            assert!(
                f.avail_phys < 1024u64 * 1024 * 1024 * 1024,
                "可用物理内存不可能是 1 TB 以上：{}",
                f.avail_phys
            );
            assert!(
                f.commit_headroom > 0,
                "有了物理内存却拿不到提交余量，说明 MEMORYSTATUSEX 的字段对不上"
            );
        }
    }

    /// 端到端：真实内存 → 预算 → 只读能开、离谱的可写不能开。
    #[test]
    fn real_memory_feeds_the_budget() {
        let f = facts();
        if f.usable() == 0 {
            return; // 查不到的机器上这条跳过（`budget` 对 0 有专门处理）
        }
        let b = Budget::default();
        assert!(b.available(f) > 0, "真机上预算不该是 0");
        assert!(
            b.check(f, &[], Request::read_only(50 * 1024 * 1024 * 1024)).is_allow(),
            "只读与文件大小无关，50 GB 也该放行"
        );
        assert!(
            !b.check(f, &[], Request::writable(500 * 1024 * 1024 * 1024)).is_allow(),
            "500 GB 可写任何机器都放不下"
        );
    }
}
