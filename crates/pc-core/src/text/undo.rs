//! 会话级撤销栈：**栈本体**（不依赖界面、不认识行表也不认识对齐表）。
//!
//! 为什么单独抽出来（2026-11-25 搭档提的"接口由外部实现"）：
//!
//! - **谁持有**：一个文本比较会话一个实例，由页面持有；编辑器不再自己持栈。
//!   三个键（回车 / 行首退格 / 行尾删除）都会**改另一侧的行与对齐表**，
//!   按侧各建一个栈只能退一半——症状是右侧整体下挪一行、缺行删掉后回不来。
//! - **为什么不做全局单例**：全局就是隐式共享状态。多会话时"某个会话关了谁来清栈"
//!   "切会话时谁复位"会变成查不到源头的隐形约定；实例跟着会话走，创建与销毁的
//!   边界就在明处。
//! - **这里只管栈的形状**（上限、压/取/清），一步里装什么由上层定（行表 + 对齐表 +
//!   选区…）。所以它是泛型的，`pc-core` 不知道 `Row` 也不依赖 `pc-ui`。
//!
//! 分组（"同一行连续输入算一组"）不在这里：那是上层的语义，用 [`StepStack::top_mut`]
//! 就地覆盖栈顶即可。

/// 有上限的两段式栈：`undo` + `redo`。
///
/// 压新的一步会清空 `redo`（与所有编辑器的直觉一致：撤销之后又改了一笔，
/// 原来那条"重做"就不该还在）。
#[derive(Debug, Clone)]
pub struct StepStack<S> {
    undo: Vec<S>,
    redo: Vec<S>,
    /// 撤销栈最多留几步（超出丢最老的那条）。
    cap: usize,
}

impl<S> Default for StepStack<S> {
    fn default() -> Self {
        Self::new(256)
    }
}

impl<S> StepStack<S> {
    pub fn new(cap: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            cap: cap.max(1),
        }
    }

    /// 压一步（并清空重做）。
    pub fn push(&mut self, step: S) {
        self.undo.push(step);
        if self.undo.len() > self.cap {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// 栈顶那一步（分组时**就地改它**，不再压新的）。
    pub fn top_mut(&mut self) -> Option<&mut S> {
        self.undo.last_mut()
    }

    pub fn top(&self) -> Option<&S> {
        self.undo.last()
    }

    pub fn len(&self) -> usize {
        self.undo.len()
    }

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty()
    }

    /// 撤销一步：把栈顶移到 `redo`，然后返回**剩下的栈顶**（要恢复到的那个状态）。
    ///
    /// 为什么返回"剩下的栈顶"而不是被弹掉的那条：栈里的每一步都是**动作之后的
    /// 完整状态**，所以"撤销"= 回到上一条。只剩一条（基线）时返回 `None`，
    /// 调用方据此不动——退不回原文之前。
    pub fn undo(&mut self) -> Option<&S> {
        if self.undo.len() < 2 {
            return None;
        }
        let cur = self.undo.pop()?;
        self.redo.push(cur);
        self.undo.last()
    }

    /// 重做一步：把 `redo` 的栈顶移回 `undo`，返回要恢复到的那个状态。
    pub fn redo(&mut self) -> Option<&S> {
        let cur = self.redo.pop()?;
        self.undo.push(cur);
        self.undo.last()
    }

    // ---- 差量栈语义 ----
    //
    // 上面两个（`undo` / `redo`）是**状态栈**：每一步存"动作之后的完整状态"，
    // 撤销 = 回到上一条。
    //
    // 行级编辑日志是**差量栈**：每一步存"这一步改了什么"，撤销 = 把这条改动的
    // 反向重放一遍。两者差在"被弹掉的那条"是谁：状态栈要的是**剩下的栈顶**，
    // 差量栈要的是**弹掉的那条**本身。
    //
    // 为什么不克隆一份给调用方：`TextStep` 里带整张对齐表（几十万行时是 MB 级），
    // 为了借出去而克隆一次，就白省了。所以给"移出 / 放回"两个动作，由调用方
    // 用完再放回去。

    /// **移出**撤销栈顶（不压重做）。差量栈撤销的第一步。
    pub fn take_undo(&mut self) -> Option<S> {
        self.undo.pop()
    }

    /// **移出**重做栈顶（不压撤销）。差量栈重做的第一步。
    pub fn take_redo(&mut self) -> Option<S> {
        self.redo.pop()
    }

    /// 把一条差量压进**重做**栈（撤销之后调；**不清空**撤销栈）。
    pub fn push_redo(&mut self, step: S) {
        self.redo.push(step);
    }

    /// 把一条差量压回**撤销**栈（重做之后调；**不清空**重做栈）。
    pub fn push_undo(&mut self, step: S) {
        self.undo.push(step);
        if self.undo.len() > self.cap {
            self.undo.remove(0);
        }
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_returns_previous_state_and_keeps_base() {
        let mut s = StepStack::new(8);
        s.push("base");
        s.push("a");
        s.push("b");
        // 撤销两次：b → a → base；再撤就没有了（基线不退）。
        assert_eq!(s.undo(), Some(&"a"));
        assert_eq!(s.undo(), Some(&"base"));
        assert_eq!(s.undo(), None);
        // 重做两次回到 b。
        assert_eq!(s.redo(), Some(&"a"));
        assert_eq!(s.redo(), Some(&"b"));
        assert_eq!(s.redo(), None);
    }

    #[test]
    fn push_clears_redo_and_caps_length() {
        let mut s = StepStack::new(3);
        s.push(1);
        s.push(2);
        s.push(3);
        s.push(4); // 超上限：丢最老的
        assert_eq!(s.len(), 3);
        assert_eq!(s.top(), Some(&4));
        s.push(5); // → [3,4,5]
        // 撤销到最老那条就停（被丢掉的 1、2 已经回不去了）。
        assert_eq!(s.undo(), Some(&4));
        assert_eq!(s.undo(), Some(&3));
        assert_eq!(s.undo(), None);
        s.push(6); // 压新的：redo 清空
        assert_eq!(s.redo(), None);
    }

    #[test]
    fn top_mut_merges_same_group() {
        let mut s = StepStack::new(8);
        s.push(("row7", "第 1 次"));
        // 同一行的第二次输入：就地覆盖，不压新步。
        if let Some(t) = s.top_mut() {
            *t = ("row7", "第 2 次");
        }
        assert_eq!(s.len(), 1);
        assert_eq!(s.top(), Some(&("row7", "第 2 次")));
    }
    #[test]
    fn delta_stack_moves_the_piece_itself() {
        // 差量栈：弹出来的是**这一条**本身，不是"剩下的栈顶"。
        let mut s = StepStack::new(8);
        s.push("base");
        s.push("delta-a");
        s.push("delta-b");

        let b = s.take_undo().expect("有得弹");
        assert_eq!(b, "delta-b");
        s.push_redo(b);
        let a = s.take_undo().expect("还能弹");
        assert_eq!(a, "delta-a");
        s.push_redo(a);

        // 重做：按撤销的**倒序**回来（撤的是 b、a，先重做 a 再 b），
        // 取出后压回撤销栈，且**不清空重做栈**（否则连做两步就断）。
        let a = s.take_redo().expect("有得重做");
        assert_eq!(a, "delta-a");
        s.push_undo(a);
        let b = s.take_redo().expect("还能重做");
        assert_eq!(b, "delta-b");
        s.push_undo(b);
        assert_eq!(s.len(), 3, "三条都回到撤销栈（基线 + 两条差量）");
    }

}
