//! M1 空态验证页的「借住」内容。
//!
//! 这里的东西不属于 Shell 的任何一层职责（宿主 / 仲裁 / 传令），
//! 它们是**第一个页面恰好长在了 Shell 身上**：任务演示、提示演示、图标条、
//! 以及给 `--dump-state` 提供断言素材的 `dump_*`。
//!
//! 为什么单独成文件而不是继续放在 `lib.rs` 里：
//! 放在一起时，"Shell 有什么职责"和"验证页要展示什么"是同一段代码，
//! 每次读都得自己分辨。分开之后，`lib.rs` 剩下的就是职责本身，
//! 这个文件的全部内容都标着"该搬走"。
//!
//! ⚠ 搬到哪去：M2 出现真正的页面（文件夹比较 / 文本比较）时，
//! 这些内容要么被真页面取代，要么成为空态页的一部分。届时本文件整体消失。
//! 现在只做**物理搬家**——结构体与状态没动，所以行为零变化。
//! 状态成组（做成独立 `EmptyPage`）与 `Page` 契约等 M2：
//! 只有一个页面时抽象出来的契约，都是照着这一个页面猜的。

use std::time::Instant;

use gpui::*;

use pc_core::cancel::{CancelToken, TaskStatus, DEFAULT_BATCH};
use pc_core::icon::{Icon, IconScale};
use pc_core::lang::keys;
use pc_core::prompt::PromptRequest;
// `FileSystem` 是 trait：不导入的话 `fs.list_names()` 找不到方法（trait 方法不在固有实现里）。
use pc_core::{FileSystem, Role, ScaleFactor};

use crate::{Metrics, Shell, Theme};

impl Shell {

    pub(crate) fn dump_window(&self) -> serde_json::Value {
        let w = self.state.window;
        serde_json::json!({
            "x": w.x,
            "y": w.y,
            "width": w.width,
            "height": w.height,
            "maximized": w.maximized,
            // 单位写进 dump：断言脚本要能一眼看出这不是物理像素。
            "unit": "logical",
        })
    }

    /// 各视图现场的快照。
    pub(crate) fn dump_views(&self) -> serde_json::Value {
        let mut out = serde_json::Map::new();
        for (id, v) in &self.state.views {
            let cols: serde_json::Map<String, serde_json::Value> =
                v.columns.iter().map(|(k, w)| (k.clone(), serde_json::json!(w))).collect();
            out.insert(id.clone(), serde_json::json!({ "columns": cols }));
        }
        serde_json::Value::Object(out)
    }

    /// 某视图某列的宽度；没有记录时用度量给的默认值。
    pub(crate) fn column_width(&self, view: &str, column: &str, fallback: f32) -> f32 {
        self.state
            .views
            .get(view)
            .and_then(|v| v.columns.get(column))
            .map(|w| *w as f32)
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(fallback)
    }

    /// 跑一个压力任务：`total` 次空转，用来验证三条判据。
    ///
    /// 真实任务（比较十万个文件）会替换这里的循环体，但三件事不变：
    /// **分批**、**每批之后查取消**、**批间让出**。
    /// 少任何一件就是旧栈那种"点了取消还要等 8 秒"。
    // 借住（D）：任务演示属于"空态验证页"的内容，M2 有自己的任务面板后搬走。
    pub(crate) fn start_stress_task(
        &mut self,
        cx: &mut Context<Self>,
        total: u64,
        cancel_after_ms: Option<u64>,
    ) {
        let token = CancelToken::new();
        self.task_token = Some(token.clone());
        self.task = TaskStatus::Running { done: 0, total };

        cx.spawn(async move |this: WeakEntity<Shell>, cx: &mut AsyncApp| {
            let started = Instant::now();
            let mut done = 0u64;

            for (start, end) in pc_core::cancel::batches(total, DEFAULT_BATCH) {
                // ① 每批开始时查一次：这是"能在 500ms 内停"的唯一保证。
                if token.is_cancelled() {
                    this.update(cx, |shell, cx| {
                        shell.task = TaskStatus::Cancelled { done, total };
                        shell.task_token = None;
                        cx.notify();
                    })
                    .ok();
                    return;
                }

                // 诊断用的自动取消：模拟"用户在 N 毫秒后点了取消"。
                if let Some(ms) = cancel_after_ms {
                    if started.elapsed().as_millis() >= ms as u128 {
                        token.cancel();
                    }
                }

                // ② 真正的工作在这里（现在是空转）。
                let mut acc = 0u64;
                for i in start..end {
                    acc = acc.wrapping_add(i);
                }
                std::hint::black_box(acc);
                done = end;

                this.update(cx, |shell, cx| {
                    shell.task = TaskStatus::Running { done, total };
                    cx.notify();
                })
                .ok();

                // ③ 让出一次：把控制权交回事件循环，UI 才有机会绘制。
                //    少了这一句，窗口会一直白屏到任务结束——"界面卡死"就是这么来的。
                //
                // ⚠ 这里要的是"让出"，**不是"睡 1 毫秒"**。原来写的是
                // `timer(Duration::from_millis(1))`：语义不对（借定时器实现让出），
                // 而且每批平白多睡 1 ms（一万批就是 10 秒，压力演示里肉眼可见地慢）。
                // N-02 也明写全项目不用定时器轮询，唯一例外是"用户设的定时自动刷新"。
                smol::future::yield_now().await;
            }

            this.update(cx, |shell, cx| {
                shell.task = TaskStatus::Finished { done: total, total };
                shell.task_token = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 请求取消。只是**置位**，不阻塞等待——界面立刻就能响应下一次点击。
    pub(crate) fn cancel_task(&mut self) {
        if let Some(t) = &self.task_token {
            t.cancel();
        }
    }

    /// 打开一个确认框。提示基座的最小通路。
    // 借住（D）：提示演示是验证页的按钮，M2 由真正需要提示的模块自己发起。
    pub(crate) fn open_prompt_demo(&mut self, cx: &mut Context<Self>) {
        self.show_prompt(
            PromptRequest::confirm(keys::PROMPT_DEMO_TITLE, keys::PROMPT_DEMO_BODY),
            cx,
        );
    }


    pub(crate) fn icon_table(&self) -> serde_json::Value {
        let scale = IconScale::from_scale(ScaleFactor::new(pc_platform::dpi::system_scale()));
        serde_json::Value::Array(
            Icon::ALL
                .iter()
                .map(|i| {
                    serde_json::json!({
                        "name": i.name(),
                        "role": i.role().key(),
                        "asset": i.asset(scale),
                    })
                })
                .collect(),
        )
    }


    pub(crate) fn dump_drop(&self) -> serde_json::Value {
        let targets: Vec<serde_json::Value> = self
            .targets
            .specs()
            .iter()
            .map(|t| {
                serde_json::json!({
                    "id": t.id,
                    "accepts": t.accepts.iter().map(|k| k.key()).collect::<Vec<_>>(),
                    "label_key": t.label_key,
                })
            })
            .collect();

        serde_json::json!({
            "target_count": self.targets.len(),
            "targets": targets,
            "events": self
                .events
                .iter()
                .rev()
                .take(5)
                .cloned()
                .collect::<Vec<_>>(),
            "last": self.last_drop.as_ref().map(|r| serde_json::json!({
                "target": r.target,
                "kind": r.kind.key(),
                "count": r.count,
                "sample": r.sample,
            })),
        })
    }


    pub(crate) fn dump_a11y(&self) -> serde_json::Value {
        match &self.access {
            Some(t) => {
                let roles: serde_json::Map<String, serde_json::Value> = t
                    .role_counts()
                    .into_iter()
                    .map(|(k, n)| (k.to_string(), serde_json::json!(n)))
                    .collect();
                serde_json::json!({
                    "nodes": t.node_count(),
                    "roles": roles,
                    "focus_order": t.focus_order(),
                })
            }
            None => serde_json::json!({ "nodes": 0 }),
        }
    }


    pub(crate) fn dump_clipboard(&self) -> serde_json::Value {
        let snap = pc_platform::clipboard::snapshot();
        let keys = |v: Vec<pc_core::ClipFormat>| -> Vec<&'static str> {
            v.iter().map(|f| f.key()).collect()
        };
        serde_json::json!({
            "declared": keys(snap.declared.clone()),
            "available": keys(snap.available.clone()),
            "implemented": keys(snap.implemented()),
            "missing": keys(snap.missing()),
        })
    }


    pub(crate) fn dump_fs(&self) -> serde_json::Value {
        let fs = pc_platform::StdFileSystem::new();
        let exe_dir = pc_platform::exe_dir().ok();
        let items = exe_dir
            .as_ref()
            .map(|d| fs.list_names(&d.to_string_lossy()).len())
            .unwrap_or(0);
        serde_json::json!({
            "impl": fs.impl_name(),
            "methods": ["exists", "size", "list_names"],
            "exe_dir_items": items,
        })
    }


    pub(crate) fn dump_prompt(&self) -> serde_json::Value {
        match &self.prompt {
            Some(r) => serde_json::json!({
                "open": true,
                "kind": r.kind.key(),
                "title_key": r.title_key,
                "body_key": r.body_key,
                "buttons": r.buttons().iter().map(|b| b.label_key()).collect::<Vec<_>>(),
            }),
            None => serde_json::json!({ "open": false }),
        }
    }

    /// 任务行：状态 + 一个按钮。
    ///
    /// 按钮只有两种语义（开始 / 取消），所以一个按钮够用；
    /// 等真有多个任务并存时再拆成列表。
    // 借住（D）：任务行渲染，同 `start_stress_task`。
    pub(crate) fn task_row(
        &self,
        theme: Theme,
        metrics: Metrics,
        small: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let status = format!(
            "{} / {}{}",
            self.task.done(),
            self.task.total(),
            self.task
                .percent()
                .map(|p| format!("  {p}%"))
                .unwrap_or_default()
        );
        let running = self.task.is_running();
        let btn_key = if running {
            keys::TASK_CANCEL
        } else {
            keys::TASK_START
        };

        div()
            .flex()
            .flex_row()
            .gap(px(metrics.gap.value()))
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(keys::TASK_LABEL).to_string()),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextPrimary)))
                    .child(status),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::TextSecondary)))
                    .child(self.i18n.t(self.task.label_key()).to_string()),
            )
            .child(
                div()
                    .text_size(px(small))
                    .text_color(rgb(theme.color(Role::Accent)))
                    .child(self.i18n.t(btn_key).to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut Shell,
                                  _ev: &MouseDownEvent,
                                  _window: &mut Window,
                                  cx: &mut Context<Shell>| {
                                if this.task.is_running() {
                                    // 只置位、不等待：界面立刻能响应下一次点击
                                    this.cancel_task();
                                } else {
                                    this.start_stress_task(cx, 100_000, None);
                                }
                                cx.notify();
                            },
                        ),
                    ),
            )
    }

    /// 一行「标签 + 值」。标签与值是两个元素、靠间距分开，不拼字符串。
    pub(crate) fn kv_row(items: Vec<(String, String)>, theme: Theme, metrics: Metrics) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .gap(px(metrics.gap.value()))
            .children(items.into_iter().map(move |(label, value)| {
                div()
                    .flex()
                    .flex_row()
                    .gap(px(metrics.cell_padding_x.value() / 2.0))
                    .child(
                        div()
                            .text_color(rgb(theme.color(Role::TextSecondary)))
                            .child(label),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.color(Role::TextPrimary)))
                            .child(value),
                    )
            }))
    }
}
