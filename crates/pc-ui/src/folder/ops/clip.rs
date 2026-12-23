//! 文件夹比较页专用统一剪贴板（O-05 / F-1），外加带引用计数的应用级槽 [`FolderClipSlot`]。
//!
//! **全软件唯一应用级单例**：由 Shell 持有一份，不进任何会话状态、不进控制器。
//! 任一文件夹会话可复制/剪切写入（`src_root` 带来源根完整路径 + `src` 侧号），
//! 任一活动文件夹会话可粘贴（跨会话走既有快捷键/命令通道）；
//! 剪切粘贴成功才清空 `is_cut`，失败/取消保留；**切换会话不动它**。
//!
//! 生命周期（2026-12-18）：槽里有一个计数器 = 当前开着的文件夹比较页数——
//! 每开一个文件夹会话 `acquire` +1，每关一个 `release` -1；**减到 0 时销毁剪贴板**
//! （内容一并丢弃，下次再开文件夹页从空开始）。文本页/主页不计数、不读写本剪贴板。
//!
//! 主页/文本页**不读取、不显示、不消费**本剪贴板（文件夹页命令上下文才注入
//! `clip_has_items`）；文本页编辑用的剪贴板是另一条通路，互不影响。
//! 父子冗余归一仍在 `pc_core::align_ops::normalize_clip_items`。

use pc_core::RowRef;

#[derive(Default)]
pub(crate) struct FolderClip {
    items: Vec<RowRef>,
    is_cut: bool,
    /// 来源侧的**比较根完整路径**：换过目录后旧剪贴板也不会悄悄指到新目录下的同名 rel。
    src_root: String,
    /// 来源侧的**名字**（0/1）：数据侧身份，与屏幕左右无关。
    src: usize,
    /// 剪切时按可见项解析出的、成功后可能要清理的空文件夹候选（相对 `src_root`）。
    prune_dirs: Vec<String>,
}

impl FolderClip {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn items(&self) -> &[RowRef] {
        &self.items
    }

    pub(crate) fn is_cut(&self) -> bool {
        self.is_cut
    }

    pub(crate) fn src_root(&self) -> &str {
        &self.src_root
    }

    pub(crate) fn src(&self) -> usize {
        self.src
    }

    /// 剪切成功后要尝试清理的空文件夹候选（相对源根）。
    pub(crate) fn prune_dirs(&self) -> &[String] {
        &self.prune_dirs
    }

    /// 装填：整批替换。空批按**清空**处理（不留上一批残影）。
    pub(crate) fn assign(&mut self, items: Vec<RowRef>, is_cut: bool, src_root: String, src: usize) {
        self.assign_with_prune(items, is_cut, src_root, src, Vec::new());
    }

    /// 同 [`Self::assign`]，并记下按可见项解析出的空目录候选（仅剪切用）。
    pub(crate) fn assign_with_prune(
        &mut self,
        items: Vec<RowRef>,
        is_cut: bool,
        src_root: String,
        src: usize,
        prune_dirs: Vec<String>,
    ) {
        self.items = items;
        self.is_cut = is_cut;
        self.src_root = src_root;
        self.src = src & 1;
        self.prune_dirs = prune_dirs;
        if self.items.is_empty() {
            self.clear();
        }
    }

    /// 清空。**只在剪切粘贴成功后调用**（源已不在原处）；失败/取消/切会话都不清。
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// 应用级槽：持有剪贴板本体 + 活动文件夹比较页计数器（2026-12-18）。
///
/// 计数语义：**开着的文件夹比较会话数**（含后台标签、含"比两个文件"的文件夹会话），
/// 切标签不改计数；计数归零即销毁剪贴板（`clip = None`，内容随之丢弃）。
#[derive(Default)]
pub(crate) struct FolderClipSlot {
    clip: Option<FolderClip>,
    refs: usize,
}

impl FolderClipSlot {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 开一个文件夹比较页：计数 +1；从 0→1 时建立空剪贴板。返回新计数。
    pub(crate) fn acquire(&mut self) -> usize {
        if self.clip.is_none() {
            self.clip = Some(FolderClip::new());
        }
        self.refs += 1;
        self.refs
    }

    /// 关一个文件夹比较页：计数 -1（饱和到 0）；减到 0 时销毁剪贴板。返回新计数。
    pub(crate) fn release(&mut self) -> usize {
        self.refs = self.refs.saturating_sub(1);
        if self.refs == 0 {
            self.clip = None;
        }
        self.refs
    }

    /// 按"当前开着的文件夹会话数"对齐计数（启动恢复会话时用）。
    pub(crate) fn set_refs(&mut self, n: usize) {
        if n == 0 {
            self.refs = 0;
            self.clip = None;
            return;
        }
        if self.clip.is_none() {
            self.clip = Some(FolderClip::new());
        }
        self.refs = n;
    }

    pub(crate) fn refs(&self) -> usize {
        self.refs
    }

    /// 剪贴板此刻是否存在（计数 > 0）。
    pub(crate) fn is_alive(&self) -> bool {
        self.clip.is_some()
    }

    // ---- 以下透传读取：销毁（None）时一律按空剪贴板回答 ----

    pub(crate) fn is_empty(&self) -> bool {
        self.clip.as_ref().map_or(true, |c| c.is_empty())
    }

    pub(crate) fn len(&self) -> usize {
        self.clip.as_ref().map_or(0, |c| c.len())
    }

    pub(crate) fn items(&self) -> &[RowRef] {
        self.clip.as_ref().map_or(&[], |c| c.items())
    }

    pub(crate) fn is_cut(&self) -> bool {
        self.clip.as_ref().is_some_and(|c| c.is_cut())
    }

    pub(crate) fn src_root(&self) -> &str {
        self.clip.as_ref().map_or("", |c| c.src_root())
    }

    pub(crate) fn src(&self) -> usize {
        self.clip.as_ref().map_or(0, |c| c.src())
    }

    pub(crate) fn prune_dirs(&self) -> &[String] {
        self.clip.as_ref().map_or(&[], |c| c.prune_dirs())
    }

    /// 装填：没有活着的剪贴板（无文件夹页）时不动（返回是否写入成功）。
    pub(crate) fn assign(
        &mut self,
        items: Vec<RowRef>,
        is_cut: bool,
        src_root: String,
        src: usize,
    ) -> bool {
        self.assign_with_prune(items, is_cut, src_root, src, Vec::new())
    }

    /// 同 [`Self::assign`]，并记下空目录候选（仅剪切用）。
    pub(crate) fn assign_with_prune(
        &mut self,
        items: Vec<RowRef>,
        is_cut: bool,
        src_root: String,
        src: usize,
        prune_dirs: Vec<String>,
    ) -> bool {
        match self.clip.as_mut() {
            Some(c) => {
                c.assign_with_prune(items, is_cut, src_root, src, prune_dirs);
                true
            }
            None => false,
        }
    }

    /// 清空内容（不销毁槽；销毁只由计数归零触发）。
    pub(crate) fn clear(&mut self) {
        if let Some(c) = self.clip.as_mut() {
            c.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(rel: &str, is_dir: bool) -> RowRef {
        RowRef {
            rel: rel.into(),
            is_dir,
        }
    }

    #[test]
    fn copy_keeps_clip_and_cut_can_be_cleared_only_by_explicit_success() {
        let mut clip = FolderClip::new();
        assert!(clip.is_empty());

        // 复制：来源不动 → 剪贴板保留（is_cut=false）。
        clip.assign(
            vec![item("sub/a.txt", false)],
            false,
            "/A/left".to_string(),
            0,
        );
        assert!(!clip.is_empty());
        assert_eq!(clip.len(), 1);
        assert!(!clip.is_cut());
        assert_eq!(clip.src_root(), "/A/left");
        assert_eq!(clip.src(), 0);
        // 复制后失败的粘贴/取消：不清。
        // （清空由完成路径调 clear；这里验证失败分支不调时状态原样。）
        assert!(!clip.is_empty());

        // 剪切：换成 is_cut=true；成功粘贴后调用 clear → 整份清空。
        clip.assign(
            vec![item("sub", true)],
            true,
            "/A/left".to_string(),
            1,
        );
        assert!(clip.is_cut());
        assert_eq!(clip.src(), 1);
        clip.clear();
        assert!(clip.is_empty());
        assert!(!clip.is_cut());
        assert_eq!(clip.src_root(), "");
        assert_eq!(clip.src(), 0);
    }

    #[test]
    fn empty_assign_clears_previous_batch_and_src_is_one_bit() {
        let mut clip = FolderClip::new();
        clip.assign(vec![item("a.txt", false)], true, "/old".into(), 1);
        clip.assign(Vec::new(), true, "/new".into(), 7);
        assert!(clip.is_empty(), "空批按清空处理，不留残影");
        assert_eq!(clip.src(), 0);
        clip.assign(vec![item("b.txt", false)], false, "/x".into(), 9);
        assert_eq!(clip.src(), 1, "侧号只认 0/1（与来源侧名字同口径）");
    }

    #[test]
    fn absolute_src_root_travels_with_the_clip_across_roots() {
        // 剪贴板记的是来源根，而不是"当前会话的根"：粘到另一条会话的目标根时，
        // 源路径仍然按来源根拼，不会指到新目录下的同名 rel。
        let mut clip = FolderClip::new();
        clip.assign(vec![item("a.txt", false)], false, "D:/work/A/left".into(), 0);
        let src_path = pc_core::join_rel(clip.src_root(), &clip.items()[0].rel);
        assert_eq!(src_path, "D:/work/A/left/a.txt");
        assert_ne!(pc_core::join_rel("E:/backup/B/left", &clip.items()[0].rel), src_path);
    }

    #[test]
    fn slot_counts_folder_pages_and_destroys_clipboard_at_zero() {
        let mut slot = FolderClipSlot::new();
        assert_eq!(slot.refs(), 0);
        assert!(!slot.is_alive());
        assert!(slot.is_empty());
        assert_eq!(slot.len(), 0);
        assert_eq!(slot.items(), &[] as &[RowRef]);

        // 无文件夹页时写入无效（没有活着的剪贴板）。
        assert!(!slot.assign(vec![item("a.txt", false)], false, "/L".into(), 0));

        // 开第一个文件夹页：计数 1，剪贴板建立；写入有效。
        assert_eq!(slot.acquire(), 1);
        assert!(slot.is_alive());
        assert!(slot.is_empty());
        assert!(slot.assign(vec![item("a.txt", false)], true, "/L".into(), 0));
        assert_eq!(slot.len(), 1);
        assert!(slot.is_cut());

        // 开第二个文件夹页：计数 2；关掉一个（剩 1）→ 剪贴板与内容都保留（切/关会话不清）。
        assert_eq!(slot.acquire(), 2);
        assert_eq!(slot.release(), 1);
        assert!(slot.is_alive());
        assert_eq!(slot.len(), 1);
        assert_eq!(slot.src_root(), "/L");

        // 关掉最后一个：计数 0 → 剪贴板销毁（内容一并丢弃）。
        assert_eq!(slot.release(), 0);
        assert!(!slot.is_alive());
        assert!(slot.is_empty());
        assert_eq!(slot.len(), 0);
        assert_eq!(slot.src(), 0);
        assert_eq!(slot.src_root(), "");
        assert!(!slot.is_cut());
        assert!(!slot.assign(vec![item("b.txt", false)], false, "/X".into(), 1), "销毁后写不进");

        // 再开一个文件夹页：从**空**剪贴板开始，旧内容不复活。
        assert_eq!(slot.acquire(), 1);
        assert!(slot.is_alive());
        assert!(slot.is_empty());
        assert_eq!(slot.len(), 0);

        // 多余的 release 不会减成负数；归零即销毁。
        assert_eq!(slot.release(), 0);
        assert_eq!(slot.release(), 0);
        assert!(!slot.is_alive());
    }

    #[test]
    fn slot_set_refs_aligns_with_restored_folder_sessions() {
        let mut slot = FolderClipSlot::new();
        slot.set_refs(2);
        assert_eq!(slot.refs(), 2);
        assert!(slot.is_alive());
        assert!(slot.assign(vec![item("x", false)], false, "/L".into(), 0));
        slot.set_refs(0);
        assert_eq!(slot.refs(), 0);
        assert!(!slot.is_alive(), "恢复为 0 个文件夹页时剪贴板销毁");
        assert!(slot.is_empty());
        // 非零对齐不重置已有内容（启动恢复时本就是空，这里只验口径）。
        slot.set_refs(1);
        assert!(slot.assign(vec![item("y", false)], false, "/L".into(), 0));
        slot.set_refs(3);
        assert_eq!(slot.refs(), 3);
        assert_eq!(slot.len(), 1, "计数器对齐不碰内容");
    }
}
