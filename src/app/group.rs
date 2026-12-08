//! 群組編輯：動作（群組、步驟、參數、執行清單）

use super::*;
use super::helpers::{parse_hhmm, DigitKind};

impl BatchSchedulerApp {
    // --- Actions: Group Editor ---
    pub(super) fn create_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .new_group_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let desc = self
            .new_group_desc_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if name.is_empty() {
            window.push_notification(Notification::error("請輸入群組名稱"), cx);
            return;
        }
        let rule_json = serde_json::to_string(&ScheduleRule::default()).unwrap_or_default();
        let gid = {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            repo.create_job_group(&JobGroup {
                id: None,
                group_name: name.clone(),
                description: desc,
                group_mode: "MULTI".to_string(),
                schedule_rule_json: rule_json,
                created_at: None,
            })
        };
        match gid {
            Ok(id) => {
                self.new_group_name_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.new_group_desc_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                let guard = self.conn.lock().unwrap();
                let repo = Repository::new(&guard);
                self.selected_group = repo.get_job_group(id).unwrap_or(None);
                drop(repo);
                drop(guard);
                self.reload_groups(window, cx);
                window.push_notification(
                    Notification::success(format!("已建立排程群組「{name}」")),
                    cx,
                );
            }
            Err(e) => {
                window.push_notification(Notification::error(format!("建立群組失敗：{e}")), cx)
            }
        }
    }

    pub(super) fn set_group_mode(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut group) = self.selected_group.clone() else {
            return;
        };
        group.group_mode = mode.to_string();
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            let _ = repo.update_job_group(&group);
        }
        self.reload_groups(window, cx);
        window.push_notification(
            Notification::success(format!("群組執行模式已切換為 {mode}")),
            cx,
        );
    }

    pub(super) fn delete_selected_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.selected_group.clone() else {
            return;
        };
        let Some(gid) = group.id else { return };
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            let _ = repo.delete_job_group(gid);
        }
        self.selected_group = None;
        self.reload_groups(window, cx);
        window.push_notification(
            Notification::success(format!("已刪除群組「{}」", group.group_name)),
            cx,
        );
    }

    pub(super) fn add_program_to_group(
        &mut self,
        program_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gid) = self.selected_group.as_ref().and_then(|g| g.id) else {
            window.push_notification(Notification::error("請先建立或選取排程群組"), cx);
            return;
        };
        let next_order = (self.group_items.len() + 1) as i32;
        let new_item = GroupItem {
            id: None,
            group_id: gid,
            program_id,
            step_order: next_order,
            expect_exe_date_rule: "GROUP_DATE".to_string(),
            expect_exe_time: DEFAULT_EXE_TIME.to_string(),
            req_op_confirm: false,
            link_prev_sn: next_order > 1,
            pre_job_sn1: String::new(),
            pre_job_sn2: String::new(),
            pre_job_sn3: String::new(),
            rework_sn: String::new(),
            req_email: true,
            mail_recipients: String::new(),
            pre_work_note: String::new(),
            rear_work_note: String::new(),
        };
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Err(e) = repo.add_group_item(&new_item) {
                window.push_notification(
                    Notification::error(format!("加入群組步驟失敗：{e}")),
                    cx,
                );
                return;
            }
        }
        self.reload_groups(window, cx);
        window.push_notification(Notification::success("已加入排程步驟"), cx);
    }

    /// 把指定批次程式加入目前群組（預設：00:00、不勾前置工作序號、發送mail通知）。
    /// 時間 / 前置工作序號 / 發送mail通知可在群組清單中再修改，按「儲存變更」寫入。
    pub(super) fn add_program_with_options(
        &mut self,
        program_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gid) = self.selected_group.as_ref().and_then(|g| g.id) else {
            window.push_notification(Notification::error("請先建立或選取排程群組"), cx);
            return;
        };
        let next_order = (self.group_items.len() + 1) as i32;
        let new_item = GroupItem {
            id: None,
            group_id: gid,
            program_id,
            step_order: next_order,
            expect_exe_date_rule: "GROUP_DATE".to_string(),
            expect_exe_time: DEFAULT_EXE_TIME.to_string(),
            req_op_confirm: false,
            link_prev_sn: false,
            pre_job_sn1: String::new(),
            pre_job_sn2: String::new(),
            pre_job_sn3: String::new(),
            rework_sn: String::new(),
            req_email: true,
            mail_recipients: String::new(),
            pre_work_note: String::new(),
            rear_work_note: String::new(),
        };
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Err(e) = repo.add_group_item(&new_item) {
                window.push_notification(
                    Notification::error(format!("加入群組失敗：{e}")),
                    cx,
                );
                return;
            }
        }
        self.reload_groups(window, cx);
        window.push_notification(Notification::success("已加入群組"), cx);
    }

    /// 群組設定頁「儲存變更」：群組名稱 / 說明，以及群組內批次程式的
    /// 預計執行時間 / 前置工作序號 / 發送mail通知。
    /// 任何一項驗證失敗（群組名稱空白、預計執行時間不是 HH:MM）就整批不儲存。成功回傳 true
    pub(super) fn save_group_item_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // 群組名稱 / 說明
        let mut head_update: Option<JobGroup> = None;
        if let Some(g) = self.selected_group.as_ref() {
            if g.id.is_some() && g.id == self.gs_head_group {
                let name = self.gs_name_input.read(cx).value().trim().to_string();
                let desc = self.gs_desc_input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    window.push_notification(Notification::error("群組名稱不可空白"), cx);
                    return false;
                }
                if name != g.group_name.trim() || desc != g.description.trim() {
                    let mut ng = g.clone();
                    ng.group_name = name;
                    ng.description = desc;
                    head_update = Some(ng);
                }
            }
        }

        let mut updates: Vec<GroupItem> = Vec::new();
        for e in &self.gs_edits {
            let Some(it) = self.group_items.iter().find(|i| i.id == Some(e.item_id)) else {
                continue;
            };
            let raw = e.time_input.read(cx).value().trim().to_string();
            let time = if raw.is_empty() {
                String::new()
            } else {
                match parse_hhmm(&raw) {
                    Some(t) => t,
                    None => {
                        let code = self
                            .programs
                            .iter()
                            .find(|p| p.id == Some(it.program_id))
                            .map(|p| p.job_code.clone())
                            .unwrap_or_else(|| "?".to_string());
                        window.push_notification(
                            Notification::error(format!(
                                "「{code}」預計執行時間「{raw}」格式錯誤，須為 HH:MM（00:00～23:59），未儲存"
                            )),
                            cx,
                        );
                        return false;
                    }
                }
            };
            let mut n = it.clone();
            n.expect_exe_time = time;
            n.link_prev_sn = e.link_prev;
            n.req_email = e.req_email;
            updates.push(n);
        }
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Some(g) = &head_update {
                if let Err(e) = repo.update_job_group(g) {
                    window.push_notification(
                        Notification::error(format!("儲存群組名稱失敗：{e}")),
                        cx,
                    );
                    return false;
                }
            }
            for n in &updates {
                if let Err(e) = repo.update_group_item(n) {
                    window.push_notification(
                        Notification::error(format!("儲存變更失敗：{e}")),
                        cx,
                    );
                    return false;
                }
            }
        }
        // 以資料庫內容重建編輯狀態（時間會被標準化為 HH:MM）
        self.gs_edits.clear();
        self.gs_edits_group = None;
        self.reload_groups(window, cx);
        window.push_notification(Notification::success("已儲存變更"), cx);
        true
    }

    /// 拖曳排序：把 item_id 移到 target_item_id 的位置
    pub(super) fn move_group_item(
        &mut self,
        item_id: i64,
        target_item_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gid) = self.selected_group.as_ref().and_then(|g| g.id) else {
            return;
        };
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Err(e) = repo.move_group_item_to(gid, item_id, target_item_id) {
                window.push_notification(
                    Notification::error(format!("調整順序失敗：{e}")),
                    cx,
                );
                return;
            }
        }
        self.reload_groups(window, cx);
    }

    pub(super) fn new_exec_time_input(
        time: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        Self::digit_input(window, cx, DigitKind::Time, "HH:MM", time)
    }

    /// 把群組內所有批次程式加入執行清單（雙擊群組列或按「加入執行清單」）
    pub(super) fn add_exec_group(&mut self, gid: i64, window: &mut Window, cx: &mut Context<Self>) {
        let items = {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            repo.list_group_items(gid).unwrap_or_default()
        };
        if items.is_empty() {
            window.push_notification(Notification::warning("此群組尚未加入批次程式"), cx);
            return;
        }
        let mut skipped: Vec<String> = Vec::new();
        let mut added = 0usize;
        for it in items {
            // 預設輸入值尚未設定完成的程式（待設定）不可排程
            if self.program_pending(it.program_id) {
                let code = self
                    .programs
                    .iter()
                    .find(|p| p.id == Some(it.program_id))
                    .map(|p| p.job_code.clone())
                    .unwrap_or_else(|| "?".to_string());
                skipped.push(code);
                continue;
            }
            let time_input = Self::new_exec_time_input(&it.expect_exe_time, window, cx);
            self.exec_entries.push(ExecEntry {
                uid: next_exec_entry_uid(),
                program_id: it.program_id,
                source_group: Some(gid),
                time_input,
                link_prev: it.link_prev_sn,
                req_email: it.req_email,
            });
            added += 1;
        }
        if !skipped.is_empty() {
            window.push_notification(
                Notification::warning(format!(
                    "下列程式的欄位尚未全部選好預設輸入值，未加入執行清單：{}",
                    skipped.join("、")
                )),
                cx,
            );
        }
        if added > 0 {
            window.push_notification(
                Notification::success(format!("已加入執行清單（{added} 支程式）")),
                cx,
            );
        }
        cx.notify();
    }

    /// 把單一批次程式加入執行清單（雙擊程式列或按「加入執行清單」）
    pub(super) fn add_exec_program(&mut self, pid: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.program_pending(pid) {
            window.push_notification(
                Notification::warning("此批次程式的欄位尚未全部選好預設輸入值，請先到「批次程式新增」設定"),
                cx,
            );
            return;
        }
        let time_input = Self::new_exec_time_input(DEFAULT_EXE_TIME, window, cx);
        self.exec_entries.push(ExecEntry {
            uid: next_exec_entry_uid(),
            program_id: pid,
            source_group: None,
            time_input,
            link_prev: false,
            req_email: true,
        });
        window.push_notification(Notification::success("已加入執行清單"), cx);
        cx.notify();
    }

    /// 拖曳排序：把執行清單第 from 列移到第 to 列的位置
    pub(super) fn move_exec_entry(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        super::helpers::move_vec_item(&mut self.exec_entries, from, to);
        cx.notify();
    }

    /// 檢查「執行清單」每一筆的預計執行時間：空白（即時）或 HH:MM 才算正確。
    /// 有錯誤時跳出提示並回傳 false（不可進入下一步）
    pub(super) fn validate_exec_times(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        for (i, e) in self.exec_entries.iter().enumerate() {
            let raw = e.time_input.read(cx).value().trim().to_string();
            if !raw.is_empty() && parse_hhmm(&raw).is_none() {
                let code = self
                    .programs
                    .iter()
                    .find(|p| p.id == Some(e.program_id))
                    .map(|p| p.job_code.clone())
                    .unwrap_or_else(|| "?".to_string());
                window.push_notification(
                    Notification::error(format!(
                        "執行清單第 {} 筆「{code}」預計執行時間「{raw}」格式錯誤，須為 HH:MM（00:00～23:59）",
                        i + 1
                    )),
                    cx,
                );
                return false;
            }
        }
        true
    }

    /// 執行清單：把「全部預計執行時間」輸入框的時間套用到每一筆
    pub(super) fn apply_all_exec_times(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.exec_all_time_input.read(cx).value().trim().to_string();
        let Some(t) = parse_hhmm(&raw) else {
            window.push_notification(
                Notification::error("時間格式錯誤，須為 HH:MM（00:00～23:59）"),
                cx,
            );
            return;
        };
        if self.exec_entries.is_empty() {
            window.push_notification(Notification::warning("執行清單是空的"), cx);
            return;
        }
        self.exec_all_time_input
            .update(cx, |s, cx| s.set_value(t.clone(), window, cx));
        for e in &self.exec_entries {
            e.time_input.update(cx, |s, cx| s.set_value(t.clone(), window, cx));
        }
        window.push_notification(
            Notification::success(format!("已將執行清單全部預計執行時間設為 {t}")),
            cx,
        );
        cx.notify();
    }

    /// 移除執行清單內所有項目
    pub(super) fn clear_exec_entries(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exec_entries.is_empty() {
            return;
        }
        let n = self.exec_entries.len();
        self.exec_entries.clear();
        self.exec_param_rows.clear();
        self.exec_param_overrides.clear();
        self.exec_param_dirty = true;
        window.push_notification(
            Notification::success(format!("已移除執行清單全部 {n} 筆")),
            cx,
        );
        cx.notify();
    }

    /// 群組設定：把「全部預計執行時間」輸入框的時間套用到群組內每一支批次程式（需再按「儲存變更」）
    pub(super) fn apply_all_gs_times(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.gs_all_time_input.read(cx).value().trim().to_string();
        let Some(t) = parse_hhmm(&raw) else {
            window.push_notification(
                Notification::error("時間格式錯誤，須為 HH:MM（00:00～23:59）"),
                cx,
            );
            return;
        };
        if self.gs_edits.is_empty() {
            window.push_notification(Notification::warning("此群組尚未加入批次程式"), cx);
            return;
        }
        self.gs_all_time_input
            .update(cx, |s, cx| s.set_value(t.clone(), window, cx));
        for e in &self.gs_edits {
            e.time_input.update(cx, |s, cx| s.set_value(t.clone(), window, cx));
        }
        window.push_notification(
            Notification::success(format!("已將群組內全部預計執行時間設為 {t}，請按「儲存變更」")),
            cx,
        );
        cx.notify();
    }

    pub(super) fn remove_exec_entry(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.exec_entries.len() {
            self.exec_entries.remove(idx);
            cx.notify();
        }
    }

    pub(super) fn remove_group_item(&mut self, item_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group.as_ref().and_then(|g| g.id) else {
            return;
        };
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Err(e) = repo.delete_group_item(gid, item_id) {
                window.push_notification(
                    Notification::error(format!("移除群組程式失敗：{e}")),
                    cx,
                );
                return;
            }
        }
        self.reload_groups(window, cx);
        window.push_notification(Notification::success("已從群組移除"), cx);
    }

    pub(super) fn save_selected_item_common(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut item) = self.selected_item.clone() else {
            return;
        };
        item.expect_exe_time = self.item_exe_time_input.read(cx).value().trim().to_string();
        item.expect_exe_date_rule = self
            .item_exe_date_rule_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if item.expect_exe_date_rule.is_empty() {
            item.expect_exe_date_rule = "GROUP_DATE".to_string();
        }
        item.pre_job_sn1 = self.item_pre_sn1_input.read(cx).value().trim().to_string();
        item.pre_job_sn2 = self.item_pre_sn2_input.read(cx).value().trim().to_string();
        item.pre_job_sn3 = self.item_pre_sn3_input.read(cx).value().trim().to_string();
        item.rework_sn = self.item_rework_sn_input.read(cx).value().trim().to_string();
        item.mail_recipients = self.item_mail_input.read(cx).value().trim().to_string();
        item.pre_work_note = self.item_pre_note_input.read(cx).value().trim().to_string();
        item.rear_work_note = self.item_rear_note_input.read(cx).value().trim().to_string();
        item.req_op_confirm = self.item_req_op;
        item.link_prev_sn = self.item_link_prev;
        item.req_email = self.item_req_email;

        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Err(e) = repo.update_group_item(&item) {
                window.push_notification(
                    Notification::error(format!("儲存共同項目失敗：{e}")),
                    cx,
                );
                return;
            }
        }
        self.reload_groups(window, cx);
        window.push_notification(Notification::success("已儲存步驟共同項目設定！"), cx);
    }

    pub(super) fn save_item_param_with_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item.clone() else {
            window.push_notification(Notification::error("請先選取群組步驟"), cx);
            return;
        };
        let Some(item_id) = item.id else { return };
        let html_id = self.param_html_id_input.read(cx).value().trim().to_string();
        let label = self.param_label_input.read(cx).value().trim().to_string();
        let rule_value = self
            .param_rule_value_input
            .read(cx)
            .value()
            .trim()
            .to_string();

        if html_id.is_empty() {
            window.push_notification(
                Notification::error("請輸入欄位 ID (HTML ID) 與欄位名稱"),
                cx,
            );
            return;
        }
        let clean_label = if label.is_empty() {
            html_id.clone()
        } else {
            label
        };

        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            if let Err(e) = repo.set_item_param_with_field(
                item_id,
                item.program_id,
                self.param_editing_field_id,
                &self.param_field_scope,
                &html_id,
                &clean_label,
                &self.param_rule_code,
                &rule_value,
            ) {
                window.push_notification(
                    Notification::error(format!("儲存輸入參數失敗：{e}")),
                    cx,
                );
                return;
            }
        }

        self.reload_programs(cx);
        self.reload_groups(window, cx);
        window.push_notification(
            Notification::success(format!("已儲存輸入參數：{clean_label} [{html_id}]")),
            cx,
        );
    }

    pub(super) fn delete_item_param(
        &mut self,
        field_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item_id) = self.selected_item.as_ref().and_then(|i| i.id) else {
            return;
        };
        {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            let _ = repo.delete_item_param(item_id, field_id);
        }
        self.reload_groups(window, cx);
        window.push_notification(Notification::success("已清除參數規則綁定"), cx);
    }
}
