//! EMAIL設定：維護「批次程式 + 日期（民國年月 YYYMM）」對應的收件者。
//! 排程預覽（下一步）會用「批次程式工作代號 + 執行日 YYYMM」讀取這裡的資料，
//! 開始執行時把 EMAIL 填入網頁的 #mailRecipientsTr。

use super::helpers::{dropdown_item, labeled_input};
use super::*;
use ycm_batch_scheduler::db::repository::normalize_emails;
use ycm_batch_scheduler::models::EmailSetting;

/// 按鈕與視窗上顯示的說明
pub(crate) const EMAIL_SETTING_HINT: &str = "增加批次程式寄送執行結果的EMAIL。";

/// 只允許輸入數字、最多 5 碼（民國年 3 碼 + 月 2 碼）
pub(crate) fn ym_allows(text: &str) -> bool {
    text.len() <= 5 && text.chars().all(|c| c.is_ascii_digit())
}

/// 檢查 5 碼民國年月（YYYMM）：年 ≥ 1、月 01~12
fn valid_ym(ym: &str) -> bool {
    if ym.len() != 5 || !ym.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let year: u32 = ym[..3].parse().unwrap_or(0);
    let month: u32 = ym[3..].parse().unwrap_or(0);
    year >= 1 && (1..=12).contains(&month)
}

impl BatchSchedulerApp {
    pub(super) fn open_email_setting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_email_settings();
        self.em_reset_form(window, cx);
        self.em_open = true;
        cx.notify();
    }

    fn reload_email_settings(&mut self) {
        let guard = self.conn.lock().unwrap();
        self.em_list = Repository::new(&guard).list_email_settings().unwrap_or_default();
    }

    fn em_reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.em_editing = None;
        self.em_program = None;
        self.em_program_open = false;
        self.em_confirm_delete = None;
        self.em_date_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.em_mail_input
            .update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn em_start_edit(&mut self, e: EmailSetting, window: &mut Window, cx: &mut Context<Self>) {
        self.em_editing = e.id;
        self.em_program = Some(e.program_id);
        self.em_program_open = false;
        self.em_confirm_delete = None;
        self.em_date_input
            .update(cx, |s, cx| s.set_value(e.ym.clone(), window, cx));
        self.em_mail_input
            .update(cx, |s, cx| s.set_value(e.emails.clone(), window, cx));
        cx.notify();
    }

    fn em_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pid) = self.em_program else {
            window.push_notification(Notification::error("請先選擇批次程式"), cx);
            return;
        };
        let ym = self.em_date_input.read(cx).value().trim().to_string();
        if !valid_ym(&ym) {
            window.push_notification(
                Notification::error("日期須為 5 碼民國年月 YYYMM(11512)，月份 01~12"),
                cx,
            );
            return;
        }
        let raw_mail = self.em_mail_input.read(cx).value().to_string();
        let emails = match normalize_emails(&raw_mail) {
            Ok(v) => v,
            Err(msg) => {
                window.push_notification(Notification::error(msg), cx);
                return;
            }
        };
        // 修改時若改了批次程式或日期（key 變了），存好新的之後移除舊的
        let old_key_id = self.em_editing.and_then(|id| {
            self.em_list
                .iter()
                .find(|x| x.id == Some(id) && (x.program_id != pid || x.ym != ym))
                .and_then(|x| x.id)
        });
        let res = {
            let guard = self.conn.lock().unwrap();
            let repo = Repository::new(&guard);
            repo.upsert_email_setting(pid, &ym, &emails).and_then(|replaced| {
                if let Some(old) = old_key_id {
                    repo.delete_email_setting(old)?;
                }
                Ok(replaced)
            })
        };
        match res {
            Ok(replaced) => {
                let code = self
                    .programs
                    .iter()
                    .find(|p| p.id == Some(pid))
                    .map(|p| p.job_code.clone())
                    .unwrap_or_default();
                window.push_notification(
                    Notification::success(format!(
                        "已{}「{code}　{ym}」的 EMAIL",
                        if replaced { "更新" } else { "儲存" }
                    )),
                    cx,
                );
                self.reload_email_settings();
                self.em_reset_form(window, cx);
                cx.notify();
            }
            Err(e) => {
                window.push_notification(Notification::error(format!("儲存失敗：{e}")), cx);
            }
        }
    }

    fn em_delete(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let res = {
            let guard = self.conn.lock().unwrap();
            Repository::new(&guard).delete_email_setting(id)
        };
        match res {
            Ok(_) => {
                if self.em_editing == Some(id) {
                    self.em_reset_form(window, cx);
                }
                self.em_confirm_delete = None;
                self.reload_email_settings();
                window.push_notification(Notification::success("已刪除"), cx);
                cx.notify();
            }
            Err(e) => {
                window.push_notification(Notification::error(format!("刪除失敗：{e}")), cx);
            }
        }
    }

    pub(super) fn render_email_setting(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.em_open {
            return None;
        }

        // ---- 批次程式下拉式選單（帶已建檔的程式工作代號） ----
        let sel_label = self
            .em_program
            .and_then(|pid| self.programs.iter().find(|p| p.id == Some(pid)))
            .map(|p| format!("{}　{}", p.job_code, p.job_name));
        let open = self.em_program_open;
        let trigger = h_flex()
            .id("em-program-pick")
            .w_full()
            .h(px(32.))
            .px_3()
            .items_center()
            .justify_between()
            .bg(BACKGROUND)
            .border_1()
            .border_color(if open { PRIMARY } else { BORDER })
            .rounded_md()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    // 這次點擊已先被選單的「點外部關閉」處理過 → 視為關閉，不再重開
                    if this.em_closed_by == Some(ev.position) {
                        this.em_closed_by = None;
                        cx.notify();
                        return;
                    }
                    this.em_closed_by = None;
                    this.em_program_open = !this.em_program_open;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(14.))
                    .text_color(if sel_label.is_some() { FOREGROUND } else { MUTED_FOREGROUND })
                    .child(sel_label.unwrap_or_else(|| "請選擇批次程式".to_string())),
            )
            .child(div().text_xs().text_color(MUTED_FOREGROUND).child("▼"));
        let mut program_cell = div().relative().w_full().child(trigger);
        if open {
            let mut menu = v_flex()
                .id("em-program-menu")
                .w(px(360.))
                .max_h(px(240.))
                .overflow_y_scroll()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .p_1()
                .gap_0p5()
                .bg(CARD)
                .border_1()
                .border_color(BORDER)
                .rounded_md()
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if this.em_program_open {
                        this.em_program_open = false;
                        this.em_closed_by = Some(ev.position);
                        cx.notify();
                    }
                }));
            if self.programs.is_empty() {
                menu = menu.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(MUTED_FOREGROUND)
                        .child("尚無批次程式，請先到「批次程式新增」建立"),
                );
            }
            for p in &self.programs {
                let pid = p.id;
                menu = menu.child(dropdown_item(
                    SharedString::from(format!("em-pk-{}", pid.unwrap_or(0))),
                    &format!("{}　{}", p.job_code, p.job_name),
                    self.em_program == pid,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.em_program = pid;
                        this.em_program_open = false;
                        cx.notify();
                    }),
                ));
            }
            program_cell = program_cell.child(
                gpui::deferred(
                    gpui::anchored()
                        .anchor(gpui::Corner::TopLeft)
                        .offset(gpui::point(px(0.), px(36.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .with_priority(10),
            );
        }

        let editing = self.em_editing.is_some();
        let form = v_flex()
            .w_full()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(BORDER)
            .bg(BACKGROUND)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if editing { "修改 EMAIL 設定" } else { "新增 EMAIL 設定" }),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_end()
                    .child(
                        v_flex()
                            .w(px(320.))
                            .flex_shrink_0()
                            .gap_1()
                            .child(div().text_xs().text_color(MUTED_FOREGROUND).child("批次程式"))
                            .child(program_cell),
                    )
                    .child(
                        div()
                            .w(px(150.))
                            .flex_shrink_0()
                            .child(labeled_input("日期(YYYMM)", &self.em_date_input)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .child(labeled_input("EMAIL(可用 ; , 空白分隔多個)", &self.em_mail_input)),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("em-reset")
                            .label(if editing { "取消修改" } else { "清除" })
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.em_reset_form(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("em-save")
                            .primary()
                            .label("儲存")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.em_save(window, cx);
                            })),
                    ),
            );

        // ---- 已建檔的 EMAIL 設定清單 ----
        let mut list = v_flex()
            .id("em-list")
            .w_full()
            .max_h(px(280.))
            .overflow_y_scroll()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .gap_1();
        list = list.child(
            h_flex()
                .w_full()
                .px_2()
                .gap_2()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .text_color(MUTED_FOREGROUND)
                .child(div().w(px(130.)).flex_shrink_0().child("批次程式"))
                .child(div().w(px(80.)).flex_shrink_0().child("日期"))
                .child(div().flex_1().min_w_0().child("EMAIL"))
                .child(div().w(px(170.)).flex_shrink_0()),
        );
        if self.em_list.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(14.))
                    .text_color(MUTED_FOREGROUND)
                    .child("尚未建立任何 EMAIL 設定"),
            );
        }
        for e in &self.em_list {
            let eid = e.id.unwrap_or(0);
            let e_edit = e.clone();
            let confirming = self.em_confirm_delete == e.id;
            let picked = self.em_editing == e.id;
            let actions = if confirming {
                h_flex()
                    .w(px(170.))
                    .flex_shrink_0()
                    .gap_1()
                    .justify_end()
                    .child(
                        Button::new(SharedString::from(format!("em-del-yes-{eid}")))
                            .small()
                            .danger()
                            .label("確定刪除")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.em_delete(eid, window, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("em-del-no-{eid}")))
                            .small()
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.em_confirm_delete = None;
                                cx.notify();
                            })),
                    )
            } else {
                h_flex()
                    .w(px(170.))
                    .flex_shrink_0()
                    .gap_1()
                    .justify_end()
                    .child(
                        Button::new(SharedString::from(format!("em-edit-{eid}")))
                            .small()
                            .label("修改")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.em_start_edit(e_edit.clone(), window, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("em-del-{eid}")))
                            .small()
                            .danger()
                            .label("刪除")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.em_confirm_delete = Some(eid);
                                cx.notify();
                            })),
                    )
            };
            list = list.child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .text_size(px(14.))
                    .bg(if picked { SECONDARY } else { BACKGROUND })
                    .rounded_md()
                    .border_1()
                    .border_color(if picked { PRIMARY } else { BORDER })
                    .child(
                        div()
                            .w(px(130.))
                            .flex_shrink_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(e.job_code.clone()),
                    )
                    .child(div().w(px(80.)).flex_shrink_0().child(e.ym.clone()))
                    .child(div().flex_1().min_w_0().child(e.emails.clone()))
                    .child(actions),
            );
        }

        Some(
            div()
                .id("email-setting-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsl(0.0, 0.0, 0.0).opacity(0.45))
                .occlude()
                .child(
                    v_flex()
                        .w(px(860.))
                        .max_h(px(680.))
                        .p_5()
                        .gap_3()
                        .bg(CARD)
                        .rounded_lg()
                        .border_1()
                        .border_color(BORDER)
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_3()
                                        .items_baseline()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_lg()
                                                .font_weight(FontWeight::BOLD)
                                                .child("EMAIL設定"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .text_color(MUTED_FOREGROUND)
                                                .child(EMAIL_SETTING_HINT),
                                        ),
                                )
                                .child(
                                    Button::new("em-close")
                                        .label("關閉")
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.em_open = false;
                                            this.em_program_open = false;
                                            this.em_confirm_delete = None;
                                            cx.notify();
                                        })),
                                ),
                        )

                        .child(form)
                        .child(list),
                )
                .into_any_element(),
        )
    }
}
