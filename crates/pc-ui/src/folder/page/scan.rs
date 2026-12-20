//! **比较页扫描 / 验证核心**（自 compare.rs 纯搬移，E7）：后台扫描、完成收尾、取消、
//! 实时行收口、三档验证与进度行。投影在 `compare/project.rs`，刷新在 `compare/refresh.rs`。

use super::*;

impl Shell {
    /// 开始扫描：**后台线程建树**，主线程只等结果。
    ///
    /// 为什么必须后台：十万行要在主线程跑几百毫秒到几秒，那期间窗口不重绘、
    /// 点不动——"界面冻结"就是这么来的。分片让出（每批 sleep 1ms）只能缓解，
    /// 不能解决：递归建树没法在中间安全地让出控制权。
    ///
    /// 进度用两个 `AtomicU64` 从后台写、前台读。**没有百分比**：目录边扫边发现，
    /// 扫完才知道一共多少，给个百分比就是编的。
    pub(crate) fn start_scan(&mut self, cx: &mut Context<Self>) {
        crate::trace::mark("scan:start");
        let fs = self.fs.clone();
        // dump 模式同步建：快照是一次性写的，后台还没跑完就会被写走（踩过）。
        if self.dump_mode {
            let t = std::time::Instant::now();
            let batches = self
                .active_doc_mut()
                .map(|doc| doc.rebuild(fs.as_ref()))
                .unwrap_or(0);
            crate::trace::took("scan:dump-rebuild", t);
            // 同步路径一次算完，但**批次粒度与后台路径一致**：
            // dump 因此能报出"界面会分几批推进"。
            self.set_project_batches(batches);
            return;
        }

        let session = self.session.active();
        let (left, right, mut opts, scan_gen, token) = {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            // 文本会话没有目录树可扫：误调会把文本会话当文件对树去投影、搅坏状态。
            // 文本路径变更走 `Shell::refresh_after_paths_changed`（重开文本视图）。
            if doc.kind == pc_core::command::ModuleKind::Text || !doc.loaded() {
                return;
            }
            let left = doc.path0.clone();
            let right = doc.path1.clone();
            // 缓存开关已经收在树门面的 options() 里（读的是会话规则）。
            let mut opts = doc.tree.options(doc.rules());
            // 一档先建树、后台再升到目标档位（A-full）。
            let target = opts.judge.level as u8;
            if target > 1 {
                opts.judge.level = pc_core::JudgeLevel::Fast;
            }
            // 新扫描抢在旧扫描前面：先取消本会话在途扫描/升级（只动本会话）。
            let (round, token) = doc.tree.begin_scan(target);
            (left, right, opts, round, token)
        };

        // 进度走**通道**，不走"原子变量 + 定时器轮询"。
        // 轮询的毛病不只是多等一拍：它还要写三个共享原子、每拍醒来一次哪怕什么都没变。
        let (prog_tx, prog_rx) = smol::channel::unbounded::<pc_core::TreeProgress>();
        // 「扫一个填一个」：建树每判完一行就吐一条，界面按前序直接往后追加。
        let (live_tx, live_rx) = smol::channel::unbounded::<pc_core::LiveRow>();
        let bg_token = token.clone();
        let hash_token = token.clone();
        let bg_fs = fs.clone();

        let task = cx.background_executor().spawn(async move {
            // 这个点和上面的 `scan:start` 之间如果隔了一段时间，说明卡在**线程池排队**，
            // 而不是在扫盘——两者的修法完全不同（排队要减并发，扫盘要懒加载）。
            crate::trace::mark("scan:bg-begin");
            let both_dirs =
                bg_fs.is_dir(&left) == Some(true) && bg_fs.is_dir(&right) == Some(true);
            // 预扫（数总量）与建树**同时开跑**：分母晚到，行先上屏。
            //
            // 之前是"先数完再扫"：大目录光数一遍就要十几秒（`C://Windows` 实测 13 秒），
            // 这段时间表格一片空白——正是搭档说的"首次加载一个会话的时间明显变长"。
            // 现在预扫丢到旁边一个线程里，界面立刻开始出行；等它数完，进度从
            // "正在统计…" 切成百分比（`ScanProgressState::set_totals`）。
            //
            // 为什么不干脆去掉预扫：没有分母就没有百分比（2026-11-06 搭档实报过
            // "目录数一直涨、像永远走不到头"）。分母可以晚到，但不能没有。
            // 共享进度计数：建树线程写目录/条目/当前文件，哈希线程写已读字节。
            let state = std::sync::Arc::new(pc_core::ScanProgressState::new(None));
            // 先发一条"总量已知"的进度：界面从"正在统计…"切到带百分比的进度条。
            let _ = prog_tx.try_send(state.snapshot());
            // 带取消的指纹源：三档读全文时，取消要在**读文件的循环里**生效。
            // 只按条目批次查的话，一个 4GB 的镜像能让"取消"按钮按下去十几秒没反应
            // （2026-11-05 搭档实报：39G、三档，一分钟都是 0，取消也卡死）。
            //
            // 字节数**只在 `tick` 里按"判完一行的两侧大小"加一次**。
            //
            // 早先还让哈希循环按"读了多少"再加一遍 —— 同一批字节被记两次，
            // 分子就翻倍了（2026-11-06 搭档实报：80.3GB 的对比，分子跑到 160GB）。
            // 要"读到哪了"就看的"正在比较：<文件>"那一行，不要动分母。
            // 读到哪了要立刻反映到进度条上（一个 4GB 的文件要读十几秒）。
            // 这里只加"正在读"那一份，判完一行由 `finish_row` 结算并清零——
            // 两处各加一遍就是之前"分子翻倍"的成因。
            let state_for_hash = state.clone();
            let tx_for_hash = prog_tx.clone();
            let last_sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let on_bytes = std::sync::Arc::new(move |n: u64| {
                state_for_hash.add_inflight(n);
                // 节流 `100ms`：8MiB 一条，80GB 就是上万条，界面只看得见 10Hz 的变化。
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let prev = last_sent.load(std::sync::atomic::Ordering::Relaxed);
                if now.saturating_sub(prev) >= 100
                    && last_sent
                        .compare_exchange(
                            prev,
                            now,
                            std::sync::atomic::Ordering::Relaxed,
                            std::sync::atomic::Ordering::Relaxed,
                        )
                        .is_ok()
                {
                    let _ = tx_for_hash.try_send(state_for_hash.snapshot());
                }
            });
            let hasher = pc_platform::file_hash::FileHasher::with_cancel(hash_token)
                .with_progress(on_bytes);
            let cb = {
                let state = state.clone();
                let tx = prog_tx.clone();
                std::sync::Arc::new(move |_p: pc_core::TreeProgress| {
                    // `try_send` 而不是 `send().await`：这个回调是同步的，且**绝不阻塞扫盘**。
                    // 通道是无界的，正常不会失败；真失败了（前台已经退掉）就丢这条进度——
                    // 进度是锦上添花，不能因为它把扫盘卡住。
                    let _ = tx.try_send(state.snapshot());
                })
            };
            let live_fn = std::sync::Arc::new(move |lr: pc_core::LiveRow| {
                let _ = live_tx.try_send(lr);
            });
            let control = pc_core::TreeControl {
                cancel: &bg_token,
                progress: Some(cb),
                // 分母不在这里传：它由旁边的预扫线程稍后 `set_totals` 补上。
                totals: None,
                state: Some(state.clone()),
                live: Some(live_fn),
            };
            let out = if both_dirs {
                let prescan_fs = bg_fs.clone();
                let prescan_left = left.clone();
                let prescan_right = right.clone();
                let prescan_opts = opts.scan.clone();
                let prescan_token = bg_token.clone();
                let prescan_state = state.clone();
                let prescan_tx = prog_tx.clone();
                std::thread::scope(|scope| {
                    scope.spawn(move || {
                        let t = pc_core::count_totals_cancellable(
                            prescan_fs.as_ref(),
                            &prescan_left,
                            &prescan_right,
                            &prescan_opts,
                            Some(&prescan_token),
                        );
                        prescan_state.set_totals(Some(t));
                        // 立刻推一帧：界面据此从"正在统计…"切到百分比，不用等下一次
                        // 批次回报（那一批可能还在读一个大文件）。
                        let _ = prescan_tx.try_send(prescan_state.snapshot());
                    });
                    pc_core::build_tree_controlled(
                        bg_fs.as_ref(),
                        &left,
                        &right,
                        &opts,
                        &hasher,
                        Some(&control),
                    )
                })
            } else {
                // 两个文件的会话：没有目录可扫，直接一行。
                pc_core::build_file_pair_tree(bg_fs.as_ref(), &left, &right, &opts, &hasher)
            };
            crate::trace::mark("scan:bg-end");
            out
        });

        // 实时行：攒一小批再交给界面（每行一次 notify 等于每行一次重绘）。
        //
        // 两道"别等"：满 128 行立刻放；**120ms 没来新行也放**。
        // 只按行数攒的话，"条目不多、单个极大"的目录（三档要读几分钟）一行都攒不满，
        // 界面直到扫完才第一次长出来——等于没做流式（2026-11-06 实测）。
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            /// 这一轮是被"来了新行"叫醒的，还是"等太久了"。
            enum Wake {
                Row(Result<pc_core::LiveRow, smol::channel::RecvError>),
                Idle,
            }
            const FLUSH_ROWS: usize = 128;
            const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_millis(120);
            let mut batch: Vec<pc_core::LiveRow> = Vec::with_capacity(FLUSH_ROWS);
            loop {
                let wake = smol::future::or(
                    async { Wake::Row(live_rx.recv().await) },
                    async {
                        bg.timer(FLUSH_AFTER).await;
                        Wake::Idle
                    },
                )
                .await;
                match wake {
                    Wake::Row(Ok(lr)) => {
                        batch.push(lr);
                        if batch.len() < FLUSH_ROWS {
                            continue;
                        }
                    }
                    Wake::Row(Err(_)) => {
                        // 建树那边把发送端丢了 = 这一轮扫完了，剩下的先放出去。
                        if !batch.is_empty() {
                            let take = std::mem::take(&mut batch);
                            this.update(cx, |shell: &mut Shell, cx| {
                                shell.put_live_rows(take, session, scan_gen, cx)
                            })
                            .ok();
                        }
                        break;
                    }
                    // 等满了还没凑够一批：有多少放多少。
                    Wake::Idle if batch.is_empty() => continue,
                    Wake::Idle => {}
                }
                let take = std::mem::take(&mut batch);
                this.update(cx, |shell: &mut Shell, cx| {
                    shell.put_live_rows(take, session, scan_gen, cx)
                })
                .ok();
            }
        })
        .detach();

        // 进度：**事件驱动**（收到一条刷一条），不设轮询闹钟。
        //
        // 刷数字是"可以丢"的信息，唯一要管的是**别刷太勤**：扫盘每处理一批就报一次，
        // 十万行能报到上百次，每次都 `notify` 等于让界面连着重绘上百遍。
        // 所以按时间戳节流（100ms 内只更新数字、不重绘）——节流用"距上次多久"判断，
        // 仍然不需要定时器：下一次重绘由下一条进度自己带来。
        let progress = cx.spawn(async move |this, cx| {
            let mut last_paint = std::time::Instant::now();
            while let Ok(p) = prog_rx.recv().await {
                let paint = last_paint.elapsed() >= std::time::Duration::from_millis(100);
                let alive = this
                    .update(cx, |shell: &mut Shell, cx| {
                        let active = shell.session.active() == session;
                        let Some(doc) = shell.doc_mut_by_id(session) else {
                            return false;
                        };
                        // 只认本会话、本轮：旧轮次/已收尾的进度一律丢弃。
                        if !doc.tree.claim_scan(scan_gen) {
                            return false;
                        }
                        let sc = &mut doc.tree.scan;
                        sc.dirs = p.dirs;
                        sc.entries = p.entries;
                        sc.files = p.files;
                        sc.bytes = p.bytes;
                        if let Some(t) = p.totals {
                            sc.total_files = t.files;
                            sc.total_bytes = t.bytes;
                            sc.total_dirs = t.dirs;
                            sc.total_entries = t.entries;
                        }
                        sc.current = p.current.as_ref().map(|s| s.to_string());
                        if paint && active {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
                if paint {
                    last_paint = std::time::Instant::now();
                }
            }
        });

        // 收尾：后台一交卷就落地，不等闹钟。
        cx.spawn(async move |this, cx| {
            let out = task.await;
            progress.detach();
            this.update(cx, |shell: &mut Shell, cx| {
                shell.finish_scan(session, scan_gen, out, cx)
            })
            .ok();
        })
        .detach();
    }

    /// 把树投影成视图行 —— **在后台做，并且分批推**。
    ///
    /// 三段各管一件事，别混：
    ///
    /// | 段 | 在哪 | 成本 |
    /// |---|---|---|
    /// | 建树（读盘 + 配对 + 判定） | 后台线程 | 十万 0.8 s |
    /// | 展平 + 转视图模型 | 后台线程，**流式** | 十万 0.05 s |
    /// | 追加进 `rows` + 重绘 | **主线程** | 每批一次 `Arc` 交换 |
    ///
    /// 为什么分批：一次投完意味着用户要等**最后一行**算完才有东西看。
    /// 按 [`PROJECT_BATCH`] 一批推过去，十万以下一批就完（一般用户无感），
    /// 百万级则是每批各长一截——先看到的那截已经能读、能滚。
    /// 实时行的**唯一入口**：先判"这一批还属于当前这轮扫描吗"，再往下追。
    ///
    /// 为什么要判：发送端是在建树返回之后才丢的，通道里可能还剩几百条。
    /// 那几条会在 `finish_scan` + 第一批投影之后才被前台读到——不判就把它俩
    /// 当成新数据贴回去，**把刚投影好的整表盖成流式那半张**（少行、没前导线、
    /// 折叠态还是扫到一半时的），而且不会再有一次投影来纠正。
    pub(crate) fn put_live_rows(
        &mut self,
        rows: Vec<pc_core::LiveRow>,
        session: pc_core::command::SessionId,
        round: u64,
        cx: &mut Context<Self>,
    ) {
        let active = self.session.active() == session;
        let Some(doc) = self.doc_mut_by_id(session) else {
            return;
        };
        if !doc.tree.claim_scan(round) {
            return;
        }
        Self::append_live_rows_to_doc(doc, rows, active, cx);
    }

    /// 收一批"边扫边吐"的行，按展开态过滤后追到表格里（写目标会话自己的行集）。
    ///
    /// 三条口径：
    /// - **前序**：建树吐的就是最终顺序（父在子前），这里只追加、不排序；
    /// - **折叠的目录不显示子项**：用一个"祖先是否展开"的栈配合 depth 判断；
    /// - 上限 20000 行：再多就是给主线程添堵，进度条已经能说明问题了。
    fn append_live_rows_to_doc(
        doc: &mut CompareDoc,
        rows: Vec<pc_core::LiveRow>,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        const LIVE_CAP: usize = 20_000;
        const LIVE_FIRST_SCREEN: usize = 40;
        const LIVE_PAINT_GAP: std::time::Duration = std::time::Duration::from_millis(300);
        // M7：展开/折叠可见性过滤、上限与行集合入归视图模型；绘制节流与通知留 Shell。
        let (before, appended) = {
            let CompareDoc { tree, view, .. } = doc;
            view.append_live_batch(
                rows,
                &mut tree.live.started,
                &mut tree.live.stack,
                LIVE_CAP,
            )
        };
        if appended == 0 {
            return;
        }
        let now = std::time::Instant::now();
        let first_screen = before < LIVE_FIRST_SCREEN;
        let due = doc
            .tree
            .live
            .painted_at
            .map_or(true, |t| now.duration_since(t) >= LIVE_PAINT_GAP);
        if first_screen || due {
            doc.tree.live.painted_at = Some(now);
            if active {
                cx.notify();
            }
        }
    }

    /// 起一轮**后台升级**：把一档给的"相同"逐行验成最终档位的结论。
    ///
    /// 三条边界：
    /// - 只处理"两侧都在、一档说相同、还没验过内容"的行（`verify_pass` 里判）；
    /// - 升级期间表格里的「相同」画淡 + 底栏写「校验中」——定稿要求
    ///   "只比过元数据的相同"不能和"验过的相同"长一个样；
    /// - 换路径 / F5 / 取消都会把它掐掉（新树马上要顶掉旧的）。
    pub(crate) fn start_verify(&mut self, cx: &mut Context<Self>) {
        let session = self.session.active();
        let (tree, left, right, opts, round, token) = {
            let Some(doc) = self.active_doc_mut() else {
                return;
            };
            let target = doc.tree.scan.target_level;
            let round = doc.tree.scan.round;
            if target <= 1 {
                return;
            }
            let Some(tree) = doc.tree.snapshot_cloned() else {
                return;
            };
            let opts = doc.tree.options(doc.rules());
            doc.tree.verify.cancel();
            let token = pc_core::CancelToken::new();
            doc.tree.verify.token = Some(token.clone());
            doc.tree.verify.busy = true;
            doc.tree.verify.done = 0;
            doc.tree.verify.total = 0;
            doc.tree.verify.round = round;
            (tree, doc.path0.clone(), doc.path1.clone(), opts, round, token)
        };
        type Batch = (Vec<(String, pc_core::RowKind, pc_core::Verdict)>, u64, u64, bool);
        let (tx, rx) = smol::channel::unbounded::<Batch>();
        cx.background_executor()
            .spawn(async move {
                let hasher = pc_platform::file_hash::FileHasher::with_cancel(token.clone());
                let buf: std::cell::RefCell<Vec<(String, pc_core::RowKind, pc_core::Verdict)>> =
                    std::cell::RefCell::new(Vec::new());
                let tx_progress = tx.clone();
                let control = pc_core::VerifyControl {
                    cancel: &token,
                    on_row: Some(&|rel: &str, kind: pc_core::RowKind, v: pc_core::Verdict| {
                        buf.borrow_mut().push((rel.to_string(), kind, v));
                    }),
                    on_progress: Some(&|done: u64, total: u64| {
                        let batch = std::mem::take(&mut *buf.borrow_mut());
                        let _ = tx_progress.try_send((batch, done, total, false));
                    }),
                };
                let st = pc_core::verify_pass(&tree, &left, &right, &opts, &hasher, &control);
                let rest = std::mem::take(&mut *buf.borrow_mut());
                let _ = tx.try_send((rest, st.checked, st.total, true));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            while let Ok((rows, done, total, finished)) = rx.recv().await {
                let stop = this
                    .update(cx, |shell: &mut Shell, cx| {
                        shell.apply_verify(session, round, rows, done, total, finished, cx);
                        finished
                    })
                    .unwrap_or(true);
                if stop {
                    break;
                }
            }
        })
        .detach();
    }

    /// 收一批升级结果：**改树 → 重算冒泡/计数 → 重投影行**。
    ///
    /// 为什么整表重投影而不是逐行改 `RowVM`：一行变橙黄会连带父目录的冒泡、
    /// 底栏计数、排序稳定性，逐处打补丁比整表重算更容易漏。
    /// 代价是一次 `flatten + row_from`（十万行约几十毫秒），按批摊开可接受。
    fn apply_verify(
        &mut self,
        session: pc_core::command::SessionId,
        round: u64,
        rows: Vec<(String, pc_core::RowKind, pc_core::Verdict)>,
        done: u64,
        total: u64,
        finished: bool,
        cx: &mut Context<Self>,
    ) {
        let active = self.session.active() == session;
        let Some(doc) = self.doc_mut_by_id(session) else {
            return;
        };
        // 双键认领：只写发出它的会话；换扫描后旧轮次一律丢弃。
        if !doc.tree.verify.busy || doc.tree.verify.round != round {
            return;
        }
        doc.tree.verify.done = done;
        doc.tree.verify.total = total;
        doc.tree.verify.buf.extend(rows);

        // 上屏节流：400ms 一次。
        const PAINT_GAP: std::time::Duration = std::time::Duration::from_millis(400);
        let due = doc
            .tree
            .verify
            .applied_at
            .map_or(true, |t| t.elapsed() >= PAINT_GAP);
        if (!doc.tree.verify.buf.is_empty() && due) || finished {
            let batch = std::mem::take(&mut doc.tree.verify.buf);
            doc.tree.verify.applied_at = Some(std::time::Instant::now());
            if !batch.is_empty() {
                // 树门面：改树 + 重算冒泡 + 审计（只改目标会话的树）。
                doc.tree.apply_verdict_batch(batch);
                doc.refresh_rows();
            }
        }
        if finished {
            doc.tree.verify.busy = false;
            doc.tree.verifying = false;
            doc.refresh_rows();
            if active {
                doc.view.pending_restore = None;
            }
        }
        if active {
            if finished {
                let line = self.i18n.t(keys::LOG_VERIFY_DONE).to_string();
                let roots = self.active_folder_roots_label();
                self.log_folder_entry_at(&roots, line);
            }
            cx.notify();
        }
    }

    /// 「正在扫描 544 / 1310 个条目」——状态栏与小窗共用这一句。
    ///
    /// 总数来自预扫；预扫还没出结果时退回"正在统计文件…"。
    pub(crate) fn scan_count_line(&self) -> String {
        let unit = self.i18n.t(keys::SCAN_FILES_UNIT).to_string();
        if self.scan_total_files() > 0 {
            format!(
                "{} {} / {} {}",
                self.i18n.t(keys::STATUS_SCANNING),
                self.scan_files(),
                self.scan_total_files(),
                unit
            )
        } else {
            self.i18n.t(keys::SCAN_COUNTING).to_string()
        }
    }


}
