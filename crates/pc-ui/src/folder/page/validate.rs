//! **路径校验异步化**（2026-12-19）：打开/换路径/换侧后的 `fs.is_dir` + 文本探针
//! 全放后台线程；主线程只做「记录校验代次 → 装回问题/单文件标记 → 按目的继续」。
//!
//! `CompareDoc::probing` 在途时为真：`loaded()` 返回假（校验没回来前不启动扫描/读文本页），
//! 每次发起 `validate_gen += 1`，过期回调丢弃（切路径/换页/重开）。

use gpui::*;
use pc_core::command::{ModuleKind, SessionId};
use pc_core::lang::keys;

use crate::compare::{CompareDoc, PathProblem};
use crate::Shell;

/// 校验完成后要接着做的事。
#[derive(Debug, Clone, Copy)]
pub(crate) enum AfterValidate {
    /// 只装回问题（编辑器等调用方自己通知）。
    None,
    /// 活动会话换过路径：校验通过就重建页面（文本重开视图 / 文件夹重扫）。
    RefreshActive,
    /// 打开会话：校验完启动页面（文本读文件 / 文件夹扫描）并记一行打开日志。
    Open { existing: bool, kind: ModuleKind },
}

impl Shell {
    /// 发起一次后台校验（当前 `CompareDoc` 的两侧路径；`probing=true` 立即生效）。
    pub(crate) fn start_doc_validation(
        &mut self,
        doc_id: SessionId,
        after: AfterValidate,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.session.doc_mut(doc_id) else {
            return false;
        };
        let kind = doc.kind;
        let left = doc.path0.clone();
        let right = doc.path1.clone();
        let probe = doc.text_probe;
        let validate_gen = doc.validate_gen.wrapping_add(1);
        doc.validate_gen = validate_gen;
        doc.probing = true;
        let fs = self.fs.clone();
        let task = cx.background_executor().spawn(async move {
            CompareDoc::compute_validation(fs.as_ref(), kind, &left, &right, probe)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_doc_validation(doc_id, validate_gen, res, after, cx);
            });
        })
        .detach();
        true
    }

    /// 后台校验回来：核对代次 → 装回问题/单文件标记 → 按 `after` 继续。
    fn finish_doc_validation(
        &mut self,
        doc_id: SessionId,
        validate_gen: u64,
        res: (Option<PathProblem>, Option<PathProblem>, bool),
        after: AfterValidate,
        cx: &mut Context<Self>,
    ) {
        let still = if let Some(doc) = self.session.doc_mut(doc_id) {
            if doc.validate_gen != validate_gen {
                false
            } else {
                doc.apply_validation(res.0, res.1, res.2);
                true
            }
        } else {
            false
        };
        if !still {
            return;
        }
        match after {
            AfterValidate::None => {
                cx.notify();
            }
            AfterValidate::RefreshActive => {
                if self.session.active() == doc_id {
                    self.refresh_after_paths_changed(cx);
                    self.arm_auto_refresh(cx);
                }
                cx.notify();
            }
            AfterValidate::Open { existing, kind } => {
                let is_active = self.session.active() == doc_id;
                // 按**这条会话**记（不能记活动会话：两条同时打开时先回来的那条不是活动页）。
                self.remember_session(doc_id, pc_platform::clock::unix_now());
                self.arm_auto_refresh(cx);
                let loaded = self
                    .session.doc(doc_id)
                    .map(|d| d.loaded())
                    .unwrap_or(false);
                if is_active {
                    if loaded {
                        let is_text = self
                            .session.doc(doc_id)
                            .map(|d| d.kind == ModuleKind::Text)
                            .unwrap_or(false);
                        if is_text {
                            // 打开完成后再执行文本造现场诊断（fills / 脏行 / 保存等，见 async_io.rs）。
                            self.folder_diag.pending_text_open_diag = true;
                            self.reload_text(cx);
                        } else {
                            self.start_scan(cx);
                        }
                    } else {
                        // 校验没过（缺路径/类型不对）：与旧同步路径一致——不启动扫描/读文件，
                        // 页面显示问题提示（上面 apply_validation 已写入）。
                        self.start_scan(cx);
                    }
                    let key = if existing {
                        keys::LOG_OP_OPENED
                    } else {
                        keys::LOG_OP_CREATED
                    };
                    let action = self.i18n.t(key).to_string();
                    let line = if kind == ModuleKind::Folder {
                        let (l, r) = self
                            .active_doc()
                            .map(|d| (d.path0.clone(), d.path1.clone()))
                            .unwrap_or_default();
                        let obj = self.folder_roots_label(&l, &r);
                        self.log_folder_entry(&obj, &action)
                    } else {
                        self.log_entry_text("", "", &action)
                    };
                    self.log_op(line);
                } else if let Some(doc) = self.session.doc_mut(doc_id) {
                    // 还没等校验回来用户切走了：标记待重建，激活时按新规则/新路径再算。
                    doc.pending_rebuild = true;
                    if let Some(ctrl) = doc.folder_controller_mut() {
                        ctrl.request_rescan();
                    }
                }
                cx.notify();
            }
        }
    }
}
