//! **Shell 的 `--dump-state` 段**（自 `lib.rs` 外移，E7）：视图/会话/配置/日志等现场快照。

use crate::*;

impl DumpState for Shell {
    fn dump_state(&self) -> serde_json::Value {
        let rename_edit = self.rename_edit_info();
        let roles: serde_json::Map<String, serde_json::Value> = self
            .theme
            .dump_roles()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
            .collect();
        let fonts: serde_json::Map<String, serde_json::Value> = self
            .theme
            .dump_fonts()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
            .collect();
        let metrics: serde_json::Map<String, serde_json::Value> = self
            .metrics
            .dump()
            .into_iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
            .collect();

        let small = self.theme.font_size(FontRole::Small);
        let sample_keys = [
            keys::APP_TITLE,
            keys::ROOT_EMPTY,
            keys::CMD_TOGGLE_THEME,
            keys::CMD_HINT,
        ];
        let mut strings = serde_json::Map::new();
        let mut widths = serde_json::Map::new();
        for k in sample_keys {
            let text = self.i18n.t(k);
            strings.insert(k.to_string(), serde_json::Value::String(text.to_string()));
            widths.insert(
                k.to_string(),
                serde_json::json!(estimate_width(text, small).round()),
            );
        }

        let mut compare = serde_json::Map::new();
        for tag in pc_core::lang::builtin_tags() {
            let (pack, _) = pc_core::lang::load(tag, None);
            let mut per_key = serde_json::Map::new();
            for k in sample_keys {
                let text = pack.t(k);
                per_key.insert(
                    k.to_string(),
                    serde_json::json!(estimate_width(text, small).round()),
                );
            }
            compare.insert(tag.to_string(), serde_json::Value::Object(per_key));
        }

        // 命令表：id / 显示名 / 生效键位。断言脚本靠它验"键位来自配置"。
        let cmds: Vec<serde_json::Value> = self
            .commands
            .rows()
            .iter()
            .map(|row| {
                serde_json::json!({
                    "id": row.id.key(),
                    "name": self.i18n.t(row.id.name_key()),
                    "name_key": row.id.name_key(),
                    "binding": row.binding,
                    "scope": row.id.scope(),
                    "is_default_binding": row.binding == row.id.default_binding(),
                })
            })
            .collect();

        serde_json::json!({
            "kind": "root",
            "title": self.title.as_ref(),
            "theme": {
                "name": self.theme.name,
                "colors": roles,
                "fonts": fonts,
            },
            "metrics": {
                "density": self.metrics.density.key(),
                "values": metrics,
            },
            "lang": {
                "tag": self.i18n.tag(),
                "entries": self.i18n.entries().len(),
                "strings": strings,
                "widths": widths,
                "compare": compare,
            },
            "task": {
                "status": self.task.key(),
                "done": self.task.done(),
                "total": self.task.total(),
                "percent": self.task.percent(),
            },
            // 会话栈：Shell 是唯一持有者，命令模块只看到登记结果。
            // `at_home` 为真时 active 是 0（主页），主页不参与进出栈。
            "sessions": {
                "at_home": self.session.at_home(),
                "active": self.session.active().raw(),
                "active_module": self.session.active_module().key(),
                "depth": self.session.len(),
                "stack": self
                    .session.stack()
                    .iter()
                    .map(|e| serde_json::json!({ "id": e.id.raw(), "module": e.module.key() }))
                    .collect::<Vec<_>>(),
            },
            "commands": cmds,
            // ---- S11 五条留位：dump 证明它们存在 ----
            "icons": {
                "count": pc_core::icon::ICON_COUNT,
                "table": self.icon_table(),
            },
            "drop": self.dump_drop(),
            // 会话树：行数 + 滚动几何（`max_offset > 0` 才说明内容溢出、列表真能滚）。
            "tree": session_tree::dump(self),
            // 右下「最近会话」网格的内容（与界面同一份排序结果）。
            "recent": self.recent_names(),
            // 定时重新比较：判据要能断言"设成 60 就装了 / 设成 0 就没装"。
            // `gen` 是代次，重新装一次 +1；它不是给用户看的，是给"只有一个循环"作证。
            "auto_refresh": serde_json::json!({
                "sec": self
                    .active_doc()
                    .map(|d| d.rules().auto_refresh_sec)
                    .unwrap_or_else(|| self.settings().diff.auto_refresh_sec),
                "gen": self.auto_refresh_gen,
            }),
            // 标签栏此刻在不在：主页上不该有（树 + 当前会话卡已经回答了同一件事）。
            // 报的是**画的那一处**用的判据（`tabs_visible`），两边不会各说各的。
            "tabs_visible": self.tabs_visible(),
            // 树宽：判据要能断言"拖完存下来的就是这个数"。
            "tree_width": self.session_chrome.tree_width(),
            "a11y": self.dump_a11y(),
            "clipboard": self.dump_clipboard(),
            // 行内改名：判据要能断言"按 F2 之后确实进入了编辑、在哪一行"。
            // 框里的实时文字要读实体（dump 没有 `&App`），所以报**初值**——
            // 它正是"进入编辑时框里是什么"，判据关心的就是这一条。
            "rename_edit": {
                "open": rename_edit.is_some(),
                "rel": rename_edit.as_ref().map(|e| e.0.clone()).unwrap_or_default(),
                "is_left": rename_edit.as_ref().map(|e| e.1).unwrap_or(false),
                "seed": rename_edit.as_ref().map(|e| e.2.clone()).unwrap_or_default(),
            },
            // 内部剪贴板（对齐类）：判据要能断言"剪切/复制装进去的是哪几项"。
            // 与上面那个 `clipboard`（系统剪贴板的集成快照）不是一回事。
            "align_clip": self.dump_folder_clip(),
            // 上一步文件操作能不能撤销（只一步；判据断言「有没有 / 哪一种」）。
            "folder_undo": self.dump_folder_undo(),
            "fs": self.dump_fs(),
            "prompt": self.dump_prompt(),
            // 比较页：S17 的判据（进没进来、两侧就绪没有）都在这。
            "compare": self.dump_compare(),
            // 文本页工具栏（13 颗，自绘在 `text_page` 里，**不在**文件夹页那张表上）。
            // 判据读 `view.text_toolbar`；非文本会话给 `null`，据此知道"这一页没有它"。
            // 与 `compare.toolbar` 并列而不是塞进 `compare`：两个页面的工具栏本就无关。
            "text_toolbar": self
                .active_doc()
                .filter(|d| d.has_text_view())
                .map(|_| self.dump_text_view_toolbar())
                .unwrap_or(serde_json::Value::Null),
            // 标签栏：S19 的判据（有几个标签、哪个是活动、关一个少一个）。
            "tabs": self.dump_tabs(),
            // 标签右键菜单：锚点（贴哪条标签、贴哪个高度）+ 条目 + 开没开。
            "tab_menu": self.dump_tab_menu(),
            // 日志写入状态：正常为 null。异常时界面会同步显示一行提示，
            // 这里让它可断言——"界面说有"和"dump 说有"必须是同一件事。
            // 日志：写入异常 + **登记表** + 收发计数。
            //
            // 登记表进 dump 是为了回答"这条为什么没记"——没有它，
            // 用户只能说"我明明打开了日志却没内容"，我们只能猜。
            "menu": {
                "open": self.menu_open,
                "page": self.menu_page().key(),
                // 每条命令**此刻能不能按**（与 `state` 不是一回事：方向复制随选中侧变）。
                // 单独一份映射而不是把 `groups[].items` 改成对象——那份是 id 数组，
                // s15 按数组比对，改了会把老判据全打挂。
                "usable": self.dump_menu_usable(),
                "groups": self
                    .commands
                    .menu_groups(self.menu_page())
                    .iter()
                    .map(|(g, items)| {
                        serde_json::json!({
                            "group": g,
                            "items": items.iter().map(|r| r.id.key()).collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>(),
            },
            // 选项窗口是独立视图，它的状态由它自己的 dump 负责；
            // 主视图这里只报"配置模块"的视图，供断言。
            "config": self.config.dump(),
            "log": {
                "problem": match &self.log_problem {
                    None => serde_json::Value::Null,
                    Some(LogProblem::AltPath(_)) => serde_json::json!("alt_path"),
                    Some(LogProblem::Failed(_)) => serde_json::json!("failed"),
                },
                "detail": match &self.log_problem {
                    Some(LogProblem::AltPath(d)) | Some(LogProblem::Failed(d)) => {
                        serde_json::json!(d)
                    }
                    None => serde_json::Value::Null,
                },
                "sources": match &self.sink {
                    Some(s) => s
                        .registrations()
                        .into_iter()
                        .map(|r| {
                            serde_json::json!({
                                "source": r.key,
                                "min_level": level_key(r.min_level),
                            })
                        })
                        .collect::<Vec<_>>(),
                    None => Vec::new(),
                },
                "recorded": self.sink.as_ref().map(|s| s.counters().recorded).unwrap_or(0),
                "filtered": self.sink.as_ref().map(|s| s.counters().filtered).unwrap_or(0),
            },
        })
    }
}
