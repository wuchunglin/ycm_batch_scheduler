//! 網頁匯入：輸入系統別 → 查詢 YCM 程式清單 → 勾選 → 自動開啟程式讀取欄位並匯入
//!
//! 匯入規則：本機沒有的工作代號 → 新增；已存在且沒有異動 → 不更新；
//! 有異動 → 刪除已不存在的欄位、修改有變的欄位、新增多出來的欄位。

use super::helpers::labeled_input;
use super::*;
use ycm_batch_scheduler::engine::web_import::WebProgramData;

/// 背景作業回傳給畫面的訊息
pub(super) enum WebImportMsg {
    Event(RunnerEvent),
    Query(Result<Vec<WebProgramEntry>, String>),
    Fetch(Result<WebFetchOutcome, String>),
}

enum SyncKind {
    Created(usize),
    Updated {
        added: usize,
        modified: usize,
        removed: usize,
        renamed: bool,
    },
    Unchanged,
    /// 網頁沒讀到任何欄位，但本機已有欄位：為避免誤刪，略過不處理
    SkippedEmpty,
}

/// 比對網頁讀回的資料與本機資料並寫入
fn sync_web_program(repo: &Repository<'_>, data: &WebProgramData) -> anyhow::Result<SyncKind> {
    let existing = repo.get_program_by_code(&data.job_code)?;
    let Some(ex) = existing else {
        let prog = Program {
            id: None,
            job_code: data.job_code.clone(),
            job_name: data.job_name.clone(),
            created_at: None,
        };
        repo.save_program_with_fields(&prog, &data.fields)?;
        return Ok(SyncKind::Created(data.fields.len()));
    };

    let pid = ex.id.unwrap_or(0);
    let old = repo.list_program_fields(pid)?;
    if data.fields.is_empty() && !old.is_empty() {
        return Ok(SyncKind::SkippedEmpty);
    }

    let old_by: HashMap<&str, &ProgramField> =
        old.iter().map(|f| (f.html_id.as_str(), f)).collect();
    let new_ids: HashSet<&str> = data.fields.iter().map(|f| f.html_id.as_str()).collect();

    let mut added = 0usize;
    let mut modified = 0usize;
    let mut merged: Vec<ProgramField> = Vec::new();
    for (i, nf) in data.fields.iter().enumerate() {
        match old_by.get(nf.html_id.as_str()) {
            Some(of) => {
                // 只比對網頁讀得準的項目（欄位名稱、所屬區塊）；
                // 型態 / 長度 / 必填維持本機原值，避免被網頁讀取結果覆蓋
                if of.label != nf.label || of.field_scope != nf.field_scope {
                    modified += 1;
                }
                let mut m = (*of).clone();
                m.label = nf.label.clone();
                m.field_scope = nf.field_scope.clone();
                m.sort_order = i as i32;
                merged.push(m);
            }
            None => {
                added += 1;
                let mut m = nf.clone();
                m.sort_order = i as i32;
                merged.push(m);
            }
        }
    }
    let removed = old
        .iter()
        .filter(|f| !new_ids.contains(f.html_id.as_str()))
        .count();
    let renamed = !data.job_name.is_empty() && data.job_name != ex.job_name;

    if added == 0 && modified == 0 && removed == 0 && !renamed {
        return Ok(SyncKind::Unchanged);
    }

    let prog = Program {
        id: ex.id,
        job_code: ex.job_code.clone(),
        job_name: if data.job_name.is_empty() {
            ex.job_name.clone()
        } else {
            data.job_name.clone()
        },
        created_at: ex.created_at.clone(),
    };
    repo.save_program_with_fields(&prog, &merged)?;
    Ok(SyncKind::Updated {
        added,
        modified,
        removed,
        renamed,
    })
}

impl BatchSchedulerApp {
    /// 「批次程式新增」頁按「網頁匯入」：切到網頁匯入頁
    pub(super) fn open_web_import(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.wi_busy {
            self.wi_results.clear();
            self.wi_selected.clear();
            self.wi_logs.clear();
            self.wi_summary.clear();
            self.wi_status.clear();
            self.wi_queried = false;
        }
        self.active_tab = NavTab::WebImport;
        cx.notify();
    }

    fn build_web_config(&self, cx: &Context<Self>) -> WebImportConfig {
        let c = self.build_runner_config(cx);
        WebImportConfig {
            edge_path: c.edge_path,
            target_url: c.target_url,
            pin: c.pin,
            action_timeout_sec: c.action_timeout_sec,
        }
    }

    fn wi_push_log(&mut self, line: String) {
        self.wi_logs.push(line);
        if self.wi_logs.len() > 300 {
            self.wi_logs.remove(0);
        }
    }

    /// 按「查詢程式清單」
    pub(super) fn start_web_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.wi_busy {
            return;
        }
        let system = self.wi_system_input.read(cx).value().trim().to_uppercase();
        if system.is_empty() {
            window.push_notification(Notification::error("請輸入系統別（如 DAV）"), cx);
            return;
        }
        if !system.chars().all(|c| c.is_ascii_alphanumeric()) {
            window.push_notification(Notification::error("系統別只能輸入英文字母或數字"), cx);
            return;
        }
        let fuzzy = self.wi_fuzzy_input.read(cx).value().trim().to_uppercase();
        let cfg = self.build_web_config(cx);

        self.wi_busy = true;
        self.wi_status = "啟動中...".to_string();
        self.wi_logs.clear();
        self.wi_summary.clear();
        self.wi_results.clear();
        self.wi_selected.clear();
        self.wi_queried = false;
        reset_cancel();

        append_file_log(
            "INFO",
            &format!("網頁匯入：查詢系統別 {system}，模糊查詢「{fuzzy}」"),
        );

        let (msg_tx, msg_rx) = mpsc::unbounded_channel::<WebImportMsg>();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<RunnerEvent>();
        let fwd = msg_tx.clone();
        self.tokio_rt.spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                if fwd.send(WebImportMsg::Event(ev)).is_err() {
                    break;
                }
            }
        });
        self.tokio_rt.spawn(async move {
            let r = query_programs(cfg, system, fuzzy, ev_tx).await;
            let _ = msg_tx.send(WebImportMsg::Query(r.map_err(|e| e.to_string())));
        });
        self.spawn_web_poller(msg_rx, cx);
        cx.notify();
    }

    /// 按「開始匯入」：逐支讀取勾選的程式並寫入資料庫
    pub(super) fn start_web_fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.wi_busy {
            return;
        }
        let entries: Vec<WebProgramEntry> = self
            .wi_results
            .iter()
            .filter(|e| self.wi_selected.contains(&e.job_code))
            .cloned()
            .collect();
        if entries.is_empty() {
            window.push_notification(Notification::warning("請先勾選要匯入的程式"), cx);
            return;
        }
        let cfg = self.build_web_config(cx);

        self.wi_busy = true;
        self.wi_status = "啟動中...".to_string();
        self.wi_logs.clear();
        self.wi_summary.clear();
        reset_cancel();

        append_file_log("INFO", &format!("網頁匯入：開始匯入 {} 支程式", entries.len()));

        let (msg_tx, msg_rx) = mpsc::unbounded_channel::<WebImportMsg>();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<RunnerEvent>();
        let fwd = msg_tx.clone();
        self.tokio_rt.spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                if fwd.send(WebImportMsg::Event(ev)).is_err() {
                    break;
                }
            }
        });
        self.tokio_rt.spawn(async move {
            let r = fetch_programs(cfg, entries, ev_tx).await;
            let _ = msg_tx.send(WebImportMsg::Fetch(r.map_err(|e| e.to_string())));
        });
        self.spawn_web_poller(msg_rx, cx);
        cx.notify();
    }

    /// 持續把背景作業的訊息接回畫面，收到最終結果（查詢 / 匯入）後結束
    fn spawn_web_poller(
        &mut self,
        mut rx: mpsc::UnboundedReceiver<WebImportMsg>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;

                let mut drained = Vec::new();
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(m) => drained.push(m),
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }

                if !drained.is_empty() {
                    let mut finished = false;
                    let updated = this.update(cx, |this, cx| {
                        for m in drained {
                            if this.handle_web_msg(m, cx) {
                                finished = true;
                            }
                        }
                        cx.notify();
                    });
                    if updated.is_err() || finished {
                        break;
                    }
                }
                if disconnected {
                    let _ = this.update(cx, |this, cx| {
                        this.wi_busy = false;
                        cx.notify();
                    });
                    break;
                }
            }
        })
        .detach();
    }

    /// 處理背景訊息；回傳 true 表示作業已結束
    fn handle_web_msg(&mut self, msg: WebImportMsg, cx: &mut Context<Self>) -> bool {
        match msg {
            WebImportMsg::Event(ev) => {
                match ev {
                    RunnerEvent::Log {
                        timestamp, message, ..
                    } => self.wi_push_log(format!("[{timestamp}] {message}")),
                    RunnerEvent::StatusChanged { step, description } => {
                        self.wi_status = format!("{step}：{description}");
                    }
                    _ => {}
                }
                false
            }
            WebImportMsg::Query(res) => {
                self.wi_busy = false;
                self.wi_queried = true;
                match res {
                    Ok(list) => {
                        self.wi_status = if list.is_empty() {
                            "查詢不到符合的程式，作業結束".to_string()
                        } else {
                            format!("查詢完成，共 {} 筆，請勾選要匯入的程式", list.len())
                        };
                        append_file_log("INFO", &self.wi_status);
                        self.wi_results = list;
                    }
                    Err(e) => {
                        self.wi_status = if e.contains(CANCEL_MSG) {
                            "已中斷作業".to_string()
                        } else {
                            format!("查詢失敗：{e}")
                        };
                        append_file_log("ERROR", &self.wi_status);
                    }
                }
                true
            }
            WebImportMsg::Fetch(res) => {
                self.wi_busy = false;
                match res {
                    Ok(outcome) => {
                        self.apply_web_programs(outcome);
                        self.reload_programs(cx);
                    }
                    Err(e) => {
                        self.wi_status = if e.contains(CANCEL_MSG) {
                            "已中斷作業".to_string()
                        } else {
                            format!("匯入失敗：{e}")
                        };
                        append_file_log("ERROR", &self.wi_status);
                    }
                }
                true
            }
        }
    }

    /// 把讀回的程式與欄位寫入資料庫（沒變化不異動；有異動才刪除 / 修改 / 新增）
    fn apply_web_programs(&mut self, outcome: WebFetchOutcome) {
        let mut lines: Vec<String> = Vec::new();
        let (mut created, mut updated, mut unchanged, mut failed) = (0usize, 0usize, 0usize, 0usize);
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            for p in &outcome.programs {
                match sync_web_program(&repo, p) {
                    Ok(SyncKind::Created(n)) => {
                        created += 1;
                        lines.push(format!("新增 {}　{}（{} 個欄位）", p.job_code, p.job_name, n));
                    }
                    Ok(SyncKind::Updated {
                        added,
                        modified,
                        removed,
                        renamed,
                    }) => {
                        updated += 1;
                        let mut parts = Vec::new();
                        if added > 0 {
                            parts.push(format!("新增欄位 {added}"));
                        }
                        if modified > 0 {
                            parts.push(format!("修改欄位 {modified}"));
                        }
                        if removed > 0 {
                            parts.push(format!("刪除欄位 {removed}"));
                        }
                        if renamed {
                            parts.push("工作名稱已更新".to_string());
                        }
                        lines.push(format!("更新 {}：{}", p.job_code, parts.join("、")));
                    }
                    Ok(SyncKind::Unchanged) => {
                        unchanged += 1;
                        lines.push(format!("{} 沒有異動，不更新", p.job_code));
                    }
                    Ok(SyncKind::SkippedEmpty) => {
                        failed += 1;
                        lines.push(format!(
                            "{} 網頁沒有讀到任何欄位，為避免誤刪本機欄位已略過",
                            p.job_code
                        ));
                    }
                    Err(e) => {
                        failed += 1;
                        lines.push(format!("{} 寫入資料庫失敗：{e}", p.job_code));
                    }
                }
            }
        }
        for (code, err) in &outcome.failures {
            failed += 1;
            lines.push(format!("{code} 讀取失敗：{err}"));
        }
        if outcome.cancelled {
            lines.push("已中斷，尚未讀取的程式不會匯入".to_string());
        }
        let head = format!(
            "匯入完成：新增 {created}、更新 {updated}、無異動 {unchanged}、失敗或略過 {failed}"
        );
        lines.insert(0, head.clone());
        for l in &lines {
            append_file_log("INFO", l);
        }
        self.wi_status = head;
        self.wi_summary = lines;
    }

    pub(super) fn render_web_import_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let busy = self.wi_busy;
        let card = || {
            v_flex()
                .w_full()
                .bg(CARD)
                .p_4()
                .rounded_lg()
                .border_1()
                .border_color(BORDER)
                .gap_3()
        };
        let existing: HashSet<String> = self
            .programs
            .iter()
            .map(|p| p.job_code.to_uppercase())
            .collect();

        let header = v_flex()
            .w_full()
            .items_start()
            .gap_2()
            .child(
                div().child(
                    Button::new("wi-back")
                        .ghost()
                        .label("← 返回批次程式新增")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.request_nav(NavTab::ProgramManager, cx);
                        })),
                ),
            )
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child("網頁匯入"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(MUTED_FOREGROUND)
                    .child("輸入系統別後查詢 YCM 程式清單，勾選要匯入的程式，系統會自動開啟 Edge 讀取每支程式的參數欄位並建檔。執行期間請勿操作電腦；查詢不到資料即結束作業。"),
            );

        let query_card = card()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("查詢條件"))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(
                        div()
                            .w(px(220.))
                            .min_w(px(160.))
                            .child(labeled_input("系統別（如 BAM）", &self.wi_system_input)),
                    )
                    .child(
                        div()
                            .w(px(260.))
                            .min_w(px(160.))
                            .child(labeled_input(
                                "工作代號模糊查詢（選填）",
                                &self.wi_fuzzy_input,
                            )),
                    )
                    .child(
                        Button::new("wi-query")
                            .primary()
                            .label("查詢程式清單")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.start_web_query(window, cx);
                            })),
                    )
                    .child(if busy {
                        Button::new("wi-cancel")
                            .danger()
                            .label("中斷")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                request_cancel();
                                this.wi_status = "中斷中...".to_string();
                                cx.notify();
                            }))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            );

        // 進度 / 日誌
        let status_card: Option<gpui::AnyElement> =
            if self.wi_status.is_empty() && self.wi_logs.is_empty() {
                None
            } else {
                let mut log_box = v_flex().w_full().gap_0p5();
                let start = self.wi_logs.len().saturating_sub(10);
                for l in &self.wi_logs[start..] {
                    log_box = log_box.child(
                        div()
                            .text_xs()
                            .text_color(MUTED_FOREGROUND)
                            .child(l.clone()),
                    );
                }
                Some(
                    card()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.wi_status.clone()),
                        )
                        .child(log_box)
                        .into_any_element(),
                )
            };

        // 查詢結果清單
        let result_card: Option<gpui::AnyElement> = if self.wi_results.is_empty() {
            None
        } else {
            let selected_cnt = self.wi_selected.len();
            let mut rows = v_flex()
                .id("wi-list")
                .w_full()
                .max_h(px(380.))
                .overflow_y_scroll()
                .track_scroll(&self.wi_list_scroll)
                .gap_1();
            // 清單本身可捲動時，滾輪只捲清單，不連動捲整個畫面
            if self.wi_list_scroll.max_offset().height > px(0.) {
                rows = rows.on_scroll_wheel(|_, _, cx| cx.stop_propagation());
            }
            for (i, e) in self.wi_results.iter().enumerate() {
                let checked = self.wi_selected.contains(&e.job_code);
                let code_c = e.job_code.clone();
                let has_local = existing.contains(&e.job_code.to_uppercase());
                rows = rows.child(
                    h_flex()
                        .id(SharedString::from(format!("wi-row-{i}")))
                        .w_full()
                        .px_3()
                        .py_0p5()
                        .gap_2()
                        .items_center()
                        .text_size(px(14.))
                        .rounded_md()
                        .border_1()
                        .border_color(if checked { PRIMARY } else { BORDER })
                        .bg(if checked { SECONDARY } else { BACKGROUND })
                        .child(
                            Checkbox::new(SharedString::from(format!("wi-chk-{i}")))
                                .checked(checked)
                                .on_click(cx.listener(move |this, c, _, cx| {
                                    if *c {
                                        this.wi_selected.insert(code_c.clone());
                                    } else {
                                        this.wi_selected.remove(&code_c);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .w(px(120.))
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(e.job_code.clone()),
                        )
                        .child(div().flex_1().min_w_0().child(e.job_name.clone()))
                        .child(
                            div()
                                .w(px(90.))
                                .flex_shrink_0()
                                .text_color(MUTED_FOREGROUND)
                                .child(e.mechanism.clone()),
                        )
                        .child(if has_local {
                            Tag::secondary().child("本機已有").into_any_element()
                        } else {
                            div().into_any_element()
                        }),
                );
            }

            Some(
                card()
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!(
                                        "查詢結果（{}）　已選 {}",
                                        self.wi_results.len(),
                                        selected_cnt
                                    )),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        Button::new("wi-sel-all")
                                            .label("全選")
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                                this.wi_selected = this
                                                    .wi_results
                                                    .iter()
                                                    .map(|e| e.job_code.clone())
                                                    .collect();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("wi-sel-none")
                                            .label("全不選")
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                                this.wi_selected.clear();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("wi-start-import")
                                            .primary()
                                            .label("開始匯入")
                                            .disabled(busy || selected_cnt == 0)
                                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                                this.start_web_fetch(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(rows)
                    .into_any_element(),
            )
        };

        // 匯入結果摘要
        let summary_card: Option<gpui::AnyElement> = if self.wi_summary.is_empty() {
            None
        } else {
            let mut box_ = v_flex().w_full().gap_1();
            for (i, l) in self.wi_summary.iter().enumerate() {
                box_ = box_.child(
                    div()
                        .text_size(px(14.))
                        .font_weight(if i == 0 {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(l.clone()),
                );
            }
            Some(
                card()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("匯入結果"))
                    .child(box_)
                    .into_any_element(),
            )
        };

        v_flex()
            .w_full()
            .items_start()
            .gap_4()
            .child(header)
            .child(query_card)
            .children(status_card)
            .children(result_card)
            .children(summary_card)
            .into_any_element()
    }
}
