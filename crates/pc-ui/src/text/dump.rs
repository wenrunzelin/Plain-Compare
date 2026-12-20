//! 文本页 dump（`--dump-state` 里的文本页段；E7 自 `compare/text_dump.rs` 收进 `text/` 域）：
//! 只 dump 新视图 `TextView` 的快照。

use crate::compare::CompareDoc;
use gpui::*;

impl crate::Shell {
    pub(crate) fn dump_text_view(&self, cx: &App) -> serde_json::Value {
        let Some(doc) = self.active_doc() else {
            return serde_json::Value::Null;
        };
        let Some(v) = doc.text_view_ref() else {
            return serde_json::Value::Null;
        };
        self.dump_text_live(doc, v, cx)
    }

    fn dump_text_live(
        &self,
        doc: &CompareDoc,
        v: &gpui::Entity<crate::view::TextView>,
        cx: &App,
    ) -> serde_json::Value {
        let tv = v.read(cx);
        let pg = tv.page();
        let vm = pg.view();
        let side_json = |i: usize| -> serde_json::Value {
            let path = if i == 0 { &doc.path0() } else { &doc.path1() };
            let mut s = serde_json::Map::new();
            s.insert("side".to_string(), serde_json::json!(i));
            s.insert("path".to_string(), serde_json::json!(path));
            match pg.file_facts(i) {
                Some(f) => {
                    s.insert("encoding".into(), serde_json::json!(f.encoding.key()));
                    let eol = if f.is_mixed() {
                        "mixed"
                    } else {
                        f.dominant().key()
                    };
                    s.insert("eol".into(), serde_json::json!(eol));
                    s.insert("lines".into(), serde_json::json!(f.lines));
                    s.insert("bytes".into(), serde_json::json!(f.bytes));
                    s.insert("readonly".into(), serde_json::json!(f.readonly));
                    s.insert("plugin".into(), serde_json::json!(f.plugin));
                    s.insert("codepage".into(), serde_json::json!(f.codepage));
                    s.insert("had_bom".into(), serde_json::json!(f.has_bom));
                    s.insert(
                        "mtime_ms".into(),
                        serde_json::json!((f.mtime_ns / 1_000_000) as i64),
                    );
                }
                None => {
                    s.insert("encoding".into(), serde_json::Value::Null);
                }
            }
            serde_json::Value::Object(s)
        };
        let focus = vm.focus();
        let sel = vm.selection();
        let sel_text = vm.selected_or_line_text();
        let edit = vm.inline().map(|b| {
            serde_json::json!({
                "row": b.row, "side": b.side, "text": b.text, "col": b.col,
                "dirty": b.dirty(),
            })
        });
        let (base, want) = vm.visible();
        let status = vm.status().map(|st| {
            serde_json::json!({
                "total": st.total, "same": st.same, "changed": st.changed, "diff": st.diff,
                "left_only": st.left_only, "right_only": st.right_only, "minor": st.minor,
                "groups": st.groups, "coarse": st.coarse,
            })
        });
        let nav = vm.nav().map(|d| {
            serde_json::json!({
                "total": d.total,
                "bands": d.bands.iter().map(|b| serde_json::json!({
                    "from": b.from, "to": b.to, "class": b.class,
                })).collect::<Vec<_>>(),
                "parts": d.parts.iter().map(|b| serde_json::json!({
                    "from": b.from, "to": b.to, "class": b.class,
                })).collect::<Vec<_>>(),
                "current_band": vm.current_band(),
            })
        });
        let find = vm.find_state().map(|f| {
            serde_json::json!({
                "side": f.side, "pat": f.pat, "count": f.count(), "cur": f.cur, "rev": f.rev,
            })
        });
        let head = |i: usize| -> Vec<String> {
            vm.rows()
                .iter()
                .take(8)
                .map(|p| {
                    let cell = if i == 0 { p.a.as_ref() } else { p.b.as_ref() };
                    cell.map(|c| c.text.clone()).unwrap_or_default()
                })
                .collect()
        };
        let rows_meta: Vec<serde_json::Value> = vm
            .rows()
            .iter()
            .take(8)
            .map(|p| {
                serde_json::json!({
                    "a": p.a.as_ref().map(|c| c.text.clone()),
                    "b": p.b.as_ref().map(|c| c.text.clone()),
                    "kind": format!("{:?}", p.kind),
                })
            })
            .collect();
        let (reloads, reload_missing) = pg.reload_counts();
        let mut out = serde_json::json!({
            "backend": "text_view",
            "side0": side_json(0),
            "side1": side_json(1),
            // F2-7b 重载留痕计数：按侧累计；reload_missing 专计 SnapshotMissing。
            "reloads": reloads,
            "reload_missing": reload_missing,
            "dirty0": pg.is_dirty(0),
            "dirty1": pg.is_dirty(1),
            "shown": vm.shown(),
            "focus": focus.map(|f| serde_json::json!({"row": f.row, "side": f.side, "col": f.col})),
            "sel": sel.map(|s| serde_json::json!({
                "side": s.side,
                "anchor": [s.anchor.0, s.anchor.1],
                "head": [s.head.0, s.head.1],
            })),
            "sel_cols": sel.map(|s| serde_json::json!({
                "side": s.side,
                "anchor": [s.anchor.0, s.anchor.1],
                "head": [s.head.0, s.head.1],
            })),
            "sel_text": sel_text,
            "edit": edit,
            "text_rows": vm.total_rows(),
            "align_drives_rows": false,
            "view": {
                "base": base, "want": want, "top": vm.view_top(),
                "viewport_rows": vm.viewport_rows(), "rows_in_window": vm.rows().len(),
                "filter": vm.filter().key(), "visible_rows": vm.display_total(),
            },
            "status": status,
            "nav": nav,
            "find": find,
            "text_head": { "side0": head(0), "side1": head(1) },
            "rows_head": rows_meta,
        });
        let _ = &mut out;
        out
    }
}
