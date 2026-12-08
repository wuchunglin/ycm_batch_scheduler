//! 共用的小型 UI 元件與工具函式

use super::*;

/// 嚴格檢查 HH:MM（兩位數時、兩位數分，00:00～23:59），格式正確回傳 "09:30"，否則回傳 None。
/// 不接受 "9:30"、"0930"、"09:3"、"24:00"、"12:60" 等。
pub(super) fn parse_hhmm(raw: &str) -> Option<String> {
    let t = raw.trim();
    let b = t.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return None;
    }
    if !(b[0].is_ascii_digit() && b[1].is_ascii_digit() && b[3].is_ascii_digit() && b[4].is_ascii_digit()) {
        return None;
    }
    let h: u32 = t[0..2].parse().ok()?;
    let m: u32 = t[3..5].parse().ok()?;
    if h < 24 && m < 60 {
        Some(format!("{:02}:{:02}", h, m))
    } else {
        None
    }
}

// ---------------- 數字限定輸入（自動帶出分隔符號） ----------------

/// 限定只能輸入數字的欄位種類
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DigitKind {
    /// 時間：只能輸入數字，自動帶出 ":" → HH:MM
    Time,
    /// 日期：只能輸入數字，自動帶出 "/" → YYY/MM/DD
    Date,
    /// 每月日期：只能輸入數字（多個日期以逗號分隔，如 1,15）
    Days,
}

impl DigitKind {
    /// 輸入框允許出現的字元（數字 + 該欄位的分隔符號）；其他字元一律擋掉
    fn allows(self, text: &str) -> bool {
        text.chars().all(|c| {
            c.is_ascii_digit()
                || match self {
                    DigitKind::Time => c == ':',
                    DigitKind::Date => c == '/',
                    DigitKind::Days => c == ',',
                }
        })
    }

    /// 只取數字重新排版，並自動帶出分隔符號（輸入下一碼時才帶出，退格不會被分隔符號卡住）
    pub(super) fn format(self, raw: &str) -> String {
        match self {
            DigitKind::Time => {
                let d: String = raw.chars().filter(|c| c.is_ascii_digit()).take(4).collect();
                if d.len() > 2 {
                    format!("{}:{}", &d[..2], &d[2..])
                } else {
                    d
                }
            }
            DigitKind::Date => {
                let d: String = raw.chars().filter(|c| c.is_ascii_digit()).take(7).collect();
                if d.len() > 5 {
                    format!("{}/{}/{}", &d[..3], &d[3..5], &d[5..])
                } else if d.len() > 3 {
                    format!("{}/{}", &d[..3], &d[3..])
                } else {
                    d
                }
            }
            DigitKind::Days => {
                // 數字與逗號；不可開頭是逗號、不可連續逗號
                let mut out = String::new();
                for c in raw.chars() {
                    if c.is_ascii_digit() {
                        out.push(c);
                    } else if c == ',' && !out.is_empty() && !out.ends_with(',') {
                        out.push(c);
                    }
                }
                out
            }
        }
    }
}

impl BatchSchedulerApp {
    /// 建立「只能輸入數字」的輸入框：擋掉非數字字元，輸入時自動排成 HH:MM / YYY/MM/DD
    pub(super) fn digit_input(
        window: &mut Window,
        cx: &mut Context<Self>,
        kind: DigitKind,
        placeholder: &'static str,
        default: &str,
    ) -> Entity<InputState> {
        let default = kind.format(default);
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .validate(move |t, _| kind.allows(t))
                .default_value(default)
        });
        cx.subscribe_in(&state, window, move |_, st, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let cur = st.read(cx).value().to_string();
                let fmt = kind.format(&cur);
                if fmt != cur {
                    st.update(cx, |s, cx| s.set_value(fmt, window, cx));
                }
            }
        })
        .detach();
        state
    }
}

// ---------------- Helper Components ----------------

// ---------------- 拖曳排序 ----------------

/// 可拖曳排序的清單種類（避免把 A 清單的列拖到 B 清單）
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DragList {
    /// 群組編輯畫面的步驟
    GroupStep,
    /// 群組設定畫面「群組內的批次程式」
    GroupSetup,
    /// 排程設定及執行的「執行清單」（id = 清單索引）
    ExecEntry,
    /// 參數設定的預設輸入值選項
    DefaultValue,
}

/// 拖曳中的資料；同時作為拖曳時跟著游標的預覽元件
#[derive(Clone)]
pub(super) struct DragRow {
    pub list: DragList,
    pub id: i64,
    pub label: SharedString,
}

impl Render for DragRow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(SECONDARY)
            .border_1()
            .border_color(PRIMARY)
            .text_size(px(14.))
            .text_color(FOREGROUND)
            .child(self.label.clone())
    }
}

/// 列左側的拖曳把手：按住把手拖曳到其他列即可調整順序
pub(super) fn drag_handle(
    id: SharedString,
    list: DragList,
    row_id: i64,
    label: String,
) -> gpui::Stateful<gpui::Div> {
    let payload = DragRow {
        list,
        id: row_id,
        label: SharedString::from(label),
    };
    div()
        .id(id)
        .flex_shrink_0()
        .px_1()
        .text_color(MUTED_FOREGROUND)
        .cursor_move()
        .child("≡")
        .on_drag(payload, |d, _offset, _window, cx| cx.new(|_| d.clone()))
}

/// 拖曳經過某列時的高亮樣式（只對同一種清單生效）
pub(super) fn drag_over_style(
    style: gpui::StyleRefinement,
    dragged: &DragRow,
    list: DragList,
) -> gpui::StyleRefinement {
    if dragged.list == list {
        style.bg(SECONDARY).border_color(PRIMARY)
    } else {
        style
    }
}

/// 把 from 位置的元素移到 to 位置（其餘順延）
pub(super) fn move_vec_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
    if from < v.len() && to < v.len() && from != to {
        let item = v.remove(from);
        v.insert(to, item);
    }
}

pub(super) fn nav_vertical(
    id: &'static str,
    title: &'static str,
    is_active: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let mut col = v_flex().items_center().gap_0();
    for ch in title.chars() {
        col = col.child(
            div()
                .text_size(px(15.))
                .line_height(gpui::relative(1.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(ch.to_string()),
        );
    }
    let base = div()
        .id(SharedString::from(id))
        .px_3()
        .py_4()
        .rounded_md()
        .bg(if is_active { PRIMARY } else { CARD })
        .text_color(if is_active {
            hsl(0.0, 0.0, 100.0)
        } else {
            FOREGROUND
        });
    if disabled {
        // 執行中：頁籤鎖住，變灰且不可點
        base.opacity(0.4).child(col).into_any_element()
    } else {
        base.cursor_pointer().on_click(on_click).child(col).into_any_element()
    }
}

#[allow(dead_code)]
pub(super) fn nav_button(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    is_active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(id))
        .p_3()
        .rounded_md()
        .bg(if is_active { PRIMARY } else { CARD })
        .text_color(if is_active {
            hsl(0.0, 0.0, 100.0)
        } else {
            FOREGROUND
        })
        .cursor_pointer()
        .on_click(on_click)
        .child(
            v_flex()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).text_sm().child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(if is_active {
                            hsl(0.0, 0.0, 90.0)
                        } else {
                            MUTED_FOREGROUND
                        })
                        .child(subtitle),
                ),
        )
}

pub(super) fn labeled_input(label: &'static str, state: &Entity<InputState>) -> impl IntoElement {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(MUTED_FOREGROUND)
                .child(label),
        )
        .child(Input::new(state))
}

pub(super) fn flex_labeled_input(
    label: &'static str,
    state: &Entity<InputState>,
    min_w: gpui::Pixels,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(min_w)
        .child(labeled_input(label, state))
}

pub(super) fn scope_pill(
    label: &'static str,
    current: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let active = current == label;
    div()
        .id(SharedString::from(format!("scope-{label}")))
        .px_2()
        .py_1()
        .rounded_md()
        .bg(if active { PRIMARY } else { SECONDARY })
        .border_1()
        .border_color(if active { PRIMARY } else { BORDER })
        .text_xs()
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
}

pub(super) fn mode_pill(
    id: impl Into<SharedString>,
    label: &str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px_2()
        .py_1()
        .rounded_md()
        .bg(if active { PRIMARY } else { SECONDARY })
        .border_1()
        .border_color(if active { PRIMARY } else { BORDER })
        .text_xs()
        .cursor_pointer()
        .on_click(on_click)
        .child(label.to_string())
}

pub(super) fn dropdown_item(
    id: impl Into<SharedString>,
    label: &str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .w_full()
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .bg(if active { PRIMARY } else { CARD })
        .text_color(if active { hsl(0.0, 0.0, 100.0) } else { FOREGROUND })
        .hover(|s| s.bg(SECONDARY))
        .on_click(on_click)
        .child(label.to_string())
}

pub(super) fn rule_badge(code: &'static str, desc: &'static str) -> impl IntoElement {
    h_flex()
        .p_2()
        .bg(BACKGROUND)
        .rounded_md()
        .items_center()
        .gap_2()
        .text_xs()
        .child(Tag::primary().child(code))
        .child(div().child(desc))
}

/// 單選圓點 + 文字（14px），點擊文字或圓點皆可選取
pub(super) fn radio_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id.into())
        .gap_1()
        .items_center()
        .text_size(px(14.))
        .cursor_pointer()
        .on_click(on_click)
        .child(
            div()
                .w(px(16.))
                .h(px(16.))
                .flex_shrink_0()
                .rounded_full()
                .border_1()
                .border_color(if active { PRIMARY } else { BORDER })
                .bg(CARD)
                .flex()
                .items_center()
                .justify_center()
                .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(if active {
                    PRIMARY
                } else {
                    CARD
                })),
        )
        .child(label.into())
}


/// 清單滾輪守衛：清單還能往滾動方向捲時，滾輪只捲清單（不連動整個畫面）；
/// 已捲到頂還往上、或到底還往下滾時，不攔截，讓滾輪改捲整個畫面。
pub(super) fn wheel_guard(
    handle: ScrollHandle,
) -> impl Fn(&ScrollWheelEvent, &mut Window, &mut App) + 'static {
    move |ev, _window, cx| {
        let max = handle.max_offset().height;
        if max <= px(0.) {
            return; // 清單內容沒超出高度：整頁照常捲動
        }
        let dy = ev.delta.pixel_delta(px(20.)).y;
        let off = handle.offset().y; // 0（頂）~ -max（底）
        let at_top = off >= px(-0.5);
        let at_bottom = off <= -max + px(0.5);
        if (dy > px(0.) && at_top) || (dy < px(0.) && at_bottom) {
            return; // 到頂 / 到底：放行給整個畫面
        }
        cx.stop_propagation();
    }
}
