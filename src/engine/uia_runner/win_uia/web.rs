//! 網頁匯入（Windows UIA）：查詢 YCM 程式清單、逐支開啟程式表單讀取參數欄位。
//! 這是 win_uia 的子模組，可直接使用上層的私有函式（find_by_id、click_id、ensure_logged_in…）。

use super::*;

use crate::engine::web_import::{
    WebFetchOutcome, WebImportConfig, WebProgramData, WebProgramEntry,
};
use crate::models::ProgramField;
use windows::Win32::UI::Accessibility::{
    UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_EditControlTypeId,
    UIA_HyperlinkControlTypeId, UIA_ImageControlTypeId, UIA_RadioButtonControlTypeId,
};

// ====================================================================
// 網頁匯入：查詢 YCM 程式清單、逐支開啟程式表單讀取參數欄位
// ====================================================================

pub async fn web_query_uia(
    cfg: WebImportConfig,
    system: String,
    fuzzy: String,
    tx: UnboundedSender<RunnerEvent>,
) -> Result<Vec<WebProgramEntry>> {
    let (done_tx, done_rx) = oneshot::channel::<Result<Vec<WebProgramEntry>>>();
    thread::Builder::new()
        .name("ycm-uia-web-query".to_string())
        .spawn(move || {
            let res = run_web_query_thread(&cfg, &system, &fuzzy, &tx);
            let _ = done_tx.send(res);
        })
        .map_err(|e| anyhow!("建立網頁匯入執行緒失敗: {e}"))?;
    done_rx
        .await
        .map_err(|_| anyhow!("網頁匯入執行緒意外中止"))?
}

pub async fn web_fetch_uia(
    cfg: WebImportConfig,
    entries: Vec<WebProgramEntry>,
    tx: UnboundedSender<RunnerEvent>,
) -> Result<WebFetchOutcome> {
    let (done_tx, done_rx) = oneshot::channel::<Result<WebFetchOutcome>>();
    thread::Builder::new()
        .name("ycm-uia-web-fetch".to_string())
        .spawn(move || {
            let res = run_web_fetch_thread(&cfg, &entries, &tx);
            let _ = done_tx.send(res);
        })
        .map_err(|e| anyhow!("建立網頁匯入執行緒失敗: {e}"))?;
    done_rx
        .await
        .map_err(|_| anyhow!("網頁匯入執行緒意外中止"))?
}

fn init_com() -> Result<()> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            return Err(anyhow!("CoInitializeEx 失敗: {hr:?}"));
        }
    }
    Ok(())
}

/// 啟動 Edge（一般設定檔）並建立 UIA 工作階段
fn open_session(
    edge_path: &str,
    url: &str,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<UiaSession> {
    emit_status(
        tx,
        "啟動瀏覽器",
        "以 Windows UI Automation 方式啟動 Microsoft Edge",
    );
    let (edge_hwnd, child) = launch_edge_uia(edge_path, url, tx)?;
    let uia: IUIAutomation = unsafe {
        CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)
            .map_err(|e| anyhow!("建立 IUIAutomation COM 失敗: {e}"))?
    };
    let root = unsafe {
        uia.ElementFromHandle(edge_hwnd)
            .map_err(|e| anyhow!("IUIAutomation::ElementFromHandle 失敗: {e}"))?
    };
    let session = UiaSession {
        uia,
        edge_hwnd,
        root,
        child,
    };
    session.focus_edge();
    Ok(session)
}

fn is_cancel_err(e: &anyhow::Error) -> bool {
    is_cancelled() || e.to_string().contains(CANCEL_MSG)
}

fn run_web_query_thread(
    cfg: &WebImportConfig,
    system: &str,
    fuzzy: &str,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<Vec<WebProgramEntry>> {
    init_com()?;
    let _com_guard = ComGuard;
    let mut session = open_session(&cfg.edge_path, &cfg.target_url, tx)?;
    let timeout = Duration::from_secs(cfg.action_timeout_sec.max(15));
    let res = web_query_workflow(&mut session, cfg, system, fuzzy, timeout, tx);
    session.close();
    if let Err(e) = &res {
        if !is_cancel_err(e) {
            emit_log(tx, "ERROR", format!("網頁查詢失敗：{e}"));
        }
    }
    res
}

fn run_web_fetch_thread(
    cfg: &WebImportConfig,
    entries: &[WebProgramEntry],
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<WebFetchOutcome> {
    init_com()?;
    let _com_guard = ComGuard;
    let mut out = WebFetchOutcome::default();
    let mut session = open_session(&cfg.edge_path, &cfg.target_url, tx)?;
    let timeout = Duration::from_secs(cfg.action_timeout_sec.max(15));
    let res = web_fetch_workflow(&mut session, cfg, entries, timeout, tx, &mut out);
    session.close();
    match res {
        Ok(()) => Ok(out),
        Err(e) => {
            if is_cancel_err(&e) {
                out.cancelled = true;
                emit_log(tx, "WARN", "已依使用者要求中斷，尚未讀取的程式不會匯入");
                Ok(out)
            } else {
                emit_log(tx, "ERROR", format!("網頁匯入失敗：{e}"));
                Err(e)
            }
        }
    }
}

fn web_query_workflow(
    s: &mut UiaSession,
    cfg: &WebImportConfig,
    system: &str,
    fuzzy: &str,
    timeout: Duration,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<Vec<WebProgramEntry>> {
    ensure_logged_in(s, &cfg.pin, tx)?;

    emit_status(tx, "等待畫面就緒", "等待 YCM 查詢頁載入");
    wait_ids_present(
        s,
        &["selectSystem", "fuzzyInquiry", "btnF4"],
        timeout.max(Duration::from_secs(60)),
    )?;

    emit_status(tx, "選擇系統別", format!("系統別：{system}"));
    if !select_system(s, system, tx)? {
        emit_log(
            tx,
            "WARN",
            format!("YCM 網頁沒有系統別「{system}」，查詢不到資料，作業結束"),
        );
        return Ok(Vec::new());
    }
    thread::sleep(Duration::from_millis(600));

    emit_status(tx, "查詢程式清單", "按 F4 查詢");
    let before = grid_signature(s);
    if !fuzzy.trim().is_empty() {
        set_id_value(s, "fuzzyInquiry", fuzzy.trim())?;
    }
    click_id(s, "btnF4")?;
    wait_grid_after_query(s, &before, timeout.max(Duration::from_secs(20)), tx)?;

    // 逐頁讀取（YCM 每頁 100 筆，可能超過 1 頁）
    let total_pages = grid_total_pages(s);
    match total_pages {
        Some(t) => emit_log(tx, "INFO", format!("查詢結果共 {t} 頁")),
        None => emit_log(tx, "WARN", "讀不到總頁數，改以「每頁筆數」判斷是否還有下一頁"),
    }

    let mut all: Vec<WebProgramEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut page = 1usize;
    loop {
        check_cancel()?;
        refresh_root(s);
        let rows = read_grid_page(s)?;
        if page == 1 {
            if let Some(g) = rows.first() {
                emit_log(
                    tx,
                    "DEBUG",
                    format!("第一列解析結果：代號={}｜名稱={}｜架構={}", g.code, g.name, g.mechanism),
                );
            }
        }
        let mut new_cnt = 0usize;
        for g in &rows {
            if seen.insert(g.code.to_uppercase()) {
                new_cnt += 1;
                all.push(WebProgramEntry {
                    job_code: g.code.clone(),
                    job_name: g.name.clone(),
                    mechanism: g.mechanism.clone(),
                });
            }
        }
        emit_status(
            tx,
            "讀取清單",
            format!("第 {page} 頁讀到 {} 筆，累計 {} 筆", rows.len(), all.len()),
        );

        let more = match total_pages {
            Some(t) => page < t,
            None => rows.len() >= 100,
        };
        if !more {
            break;
        }
        if new_cnt == 0 {
            emit_log(tx, "WARN", "翻頁後沒有新資料，停止讀取");
            break;
        }
        if page >= 300 {
            emit_log(tx, "WARN", "已讀取 300 頁，停止讀取");
            break;
        }

        let before_page = grid_signature(s);
        let clicked = click_id_visible(s, "next_t_SampleGrid_toppager")
            .or_else(|_| click_id_visible(s, "next_SampleGridPager"));
        if let Err(e) = clicked {
            emit_log(
                tx,
                "WARN",
                format!("找不到「下一頁」按鈕（{e}），只讀取到第 {page} 頁"),
            );
            break;
        }
        wait_grid_after_query(s, &before_page, timeout.max(Duration::from_secs(20)), tx)?;
        page += 1;
    }

    emit_log(tx, "SUCCESS", format!("查詢完成，共 {} 筆", all.len()));
    Ok(all)
}

fn web_fetch_workflow(
    s: &mut UiaSession,
    cfg: &WebImportConfig,
    entries: &[WebProgramEntry],
    timeout: Duration,
    tx: &UnboundedSender<RunnerEvent>,
    out: &mut WebFetchOutcome,
) -> Result<()> {
    ensure_logged_in(s, &cfg.pin, tx)?;

    for (idx, entry) in entries.iter().enumerate() {
        check_cancel()?;
        emit_status(
            tx,
            "讀取程式",
            format!("[{}/{}] {}", idx + 1, entries.len(), entry.job_code),
        );
        match fetch_one_program(s, cfg, entry, idx == 0, timeout, tx) {
            Ok(data) => {
                emit_log(
                    tx,
                    "SUCCESS",
                    format!(
                        "[{}/{}] {} 讀取完成，共 {} 個欄位",
                        idx + 1,
                        entries.len(),
                        entry.job_code,
                        data.fields.len()
                    ),
                );
                out.programs.push(data);
            }
            Err(e) => {
                if is_cancel_err(&e) {
                    return Err(e);
                }
                emit_log(
                    tx,
                    "ERROR",
                    format!("[{}/{}] {} 讀取失敗：{e}", idx + 1, entries.len(), entry.job_code),
                );
                out.failures.push((entry.job_code.clone(), e.to_string()));
            }
        }
    }
    Ok(())
}

fn fetch_one_program(
    s: &mut UiaSession,
    cfg: &WebImportConfig,
    entry: &WebProgramEntry,
    first: bool,
    timeout: Duration,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<WebProgramData> {
    let code = entry.job_code.trim().to_string();
    if !first {
        navigate_via_address_bar(s, &cfg.target_url);
    }
    wait_ids_present(
        s,
        &["fuzzyInquiry", "btnF4"],
        timeout.max(Duration::from_secs(60)),
    )?;

    let before = grid_signature(s);
    set_id_value(s, "fuzzyInquiry", &code)?;
    click_id(s, "btnF4")?;
    wait_grid_after_query(s, &before, timeout.max(Duration::from_secs(15)), tx)?;

    let row = find_grid_row_by_code(s, &code)?
        .ok_or_else(|| anyhow!("查詢 [{code}] 後，清單中找不到這個工作代號"))?;
    click_table_row(s, &row, tx)?;
    thread::sleep(Duration::from_millis(350));
    click_id(s, "btnF1")?;

    // 等表單切換（#jobCodeNumber 出現且等於工作代號）
    let deadline = Instant::now() + timeout.max(Duration::from_secs(30));
    loop {
        check_cancel()?;
        if let Ok(el) = find_by_id(s, "jobCodeNumber") {
            if get_element_text(s, &el).trim().eq_ignore_ascii_case(&code) {
                refresh_root(s);
                break;
            }
        }
        if Instant::now() >= deadline {
            return Err(anyhow!("開啟 [{code}] 表單逾時（#jobCodeNumber 未出現）"));
        }
        thread::sleep(Duration::from_millis(300));
    }

    let form_name = find_by_id(s, "jobName")
        .ok()
        .map(|el| get_element_text(s, &el).trim().to_string())
        .unwrap_or_default();
    let job_name = if form_name.is_empty() {
        entry.job_name.clone()
    } else {
        form_name
    };

    let fields = read_form_fields_stable(s, timeout, tx)?;
    if fields.is_empty() {
        let (_, diag) = scan_form_fields_flat(s);
        emit_log(tx, "WARN", format!("{code} 沒有讀到任何參數欄位。{diag}"));
        for stem in ["programParameter", "jobParameter", "jobPara"] {
            let ids = list_similar_ids(s, &format!("{stem}_0"));
            if !ids.is_empty() {
                emit_log(
                    tx,
                    "WARN",
                    format!("頁面上以 {stem} 開頭的控制項：{}", ids.join("、")),
                );
            }
        }
    }
    for f in &fields {
        emit_log(
            tx,
            "DEBUG",
            format!(
                "  {} 欄位：{}｜id={}｜{}{}",
                f.field_scope,
                f.label,
                f.html_id,
                f.tag_type,
                if f.is_required { "｜必填" } else { "" }
            ),
        );
    }
    Ok(WebProgramData {
        job_code: code,
        job_name,
        fields,
    })
}

fn wait_ids_present(
    s: &mut UiaSession,
    ids: &[&str],
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut n = 0u32;
    while Instant::now() < deadline {
        check_cancel()?;
        if ids.iter().all(|id| find_by_id(&*s, id).is_ok()) {
            return Ok(());
        }
        n += 1;
        if n % 3 == 0 {
            refresh_root(s);
        }
        thread::sleep(Duration::from_millis(350));
    }
    Err(anyhow!(
        "等待頁面元件 {} 載入逾時（請確認已登入且 YCM 頁面已開啟）",
        ids.join("、")
    ))
}

/// 捲到可視範圍後點擊（分頁按鈕用）
fn click_id_visible(s: &UiaSession, id: &str) -> Result<()> {
    let el = find_by_id(s, id)?;
    if let Ok(sp) = unsafe {
        el.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
    } {
        let _ = unsafe { sp.ScrollIntoView() };
        thread::sleep(Duration::from_millis(200));
    }
    click_uia_element(s, &el)
}

// ---------- 系統別 ----------

/// 在 #selectSystem 選取使用者輸入的系統別代號。
/// 回傳 true = 已選到；false = 網頁沒有這個系統別。
fn select_system(
    s: &mut UiaSession,
    code: &str,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<bool> {
    let want = code.trim().to_uppercase();
    let prefix = format!("{want}_");
    let is_match = |text: &str| -> bool {
        let t = text.trim().to_uppercase();
        t == want || t.starts_with(&prefix)
    };

    let combo = find_by_id(s, "selectSystem")?;

    // 1) 列出下拉選項，找出以代號開頭的那一項
    let mut option_count = 0usize;
    let mut picked: Option<IUIAutomationElement> = None;
    if let Ok(cond) = unsafe {
        s.uia.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ListItemControlTypeId.0),
        )
    } {
        if let Ok(arr) = unsafe { combo.FindAll(TreeScope_Descendants, &cond) } {
            let len = unsafe { arr.Length().unwrap_or(0) };
            for i in 0..len {
                if let Ok(item) = unsafe { arr.GetElement(i) } {
                    let name = unsafe { item.CurrentName() }
                        .map(|b| b.to_string())
                        .unwrap_or_default();
                    if name.trim().is_empty() {
                        continue;
                    }
                    option_count += 1;
                    if picked.is_none() && is_match(&name) {
                        picked = Some(item);
                    }
                }
            }
        }
    }
    emit_log(tx, "DEBUG", format!("系統別下拉選項共 {option_count} 項"));
    if option_count > 0 && picked.is_none() {
        return Ok(false);
    }

    let mut selected = false;
    if let Some(item) = &picked {
        s.focus_edge();
        if let Ok(sel) = unsafe {
            item.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                UIA_SelectionItemPatternId,
            )
        } {
            selected = unsafe { sel.Select() }.is_ok();
        }
    }
    if selected {
        return Ok(true);
    }

    // 2) 後備：聚焦下拉選單後直接打字（選項文字以代號開頭，可用鍵盤快速選取）
    s.focus_edge();
    let _ = unsafe { combo.SetFocus() };
    thread::sleep(Duration::from_millis(200));
    send_unicode_text(&want);
    thread::sleep(Duration::from_millis(700));
    let cur = get_element_text(s, &combo);
    emit_log(tx, "DEBUG", format!("系統別選取後讀回：{}", cur.trim()));
    Ok(is_match(&cur))
}

// ---------- 清單（#SampleGrid） ----------

#[derive(Debug, Clone)]
struct GridRow {
    code: String,
    name: String,
    mechanism: String,
}

fn is_job_code(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 3
        && t.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 取得一列（tr）底下每個儲存格的文字
fn row_cell_texts(s: &UiaSession, row: &IUIAutomationElement) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(cond) = unsafe { s.uia.CreateTrueCondition() } {
        if let Ok(arr) = unsafe { row.FindAll(TreeScope_Children, &cond) } {
            let len = unsafe { arr.Length().unwrap_or(0) };
            for i in 0..len {
                if let Ok(cell) = unsafe { arr.GetElement(i) } {
                    out.push(get_element_text(s, &cell).trim().to_string());
                }
            }
        }
    }
    out
}

fn parse_grid_row(s: &UiaSession, row: &IUIAutomationElement) -> Option<GridRow> {
    let mut cells = row_cell_texts(s, row);
    // 去掉前面的空白欄 / 列號欄（純數字）
    for _ in 0..2 {
        let drop_first = cells
            .first()
            .map(|c| c.is_empty() || c.chars().all(|ch| ch.is_ascii_digit()))
            .unwrap_or(false);
        if drop_first {
            cells.remove(0);
        }
    }
    if cells.len() >= 2 && is_job_code(&cells[0]) {
        return Some(GridRow {
            code: cells[0].clone(),
            name: cells[1].clone(),
            mechanism: cells.get(2).cloned().unwrap_or_default(),
        });
    }

    // 後備：用整列文字切開
    let whole = get_element_text(s, row);
    let mut toks = whole.split_whitespace();
    let mut first = toks.next()?;
    if first.chars().all(|c| c.is_ascii_digit()) {
        first = toks.next()?;
    }
    if !is_job_code(first) {
        return None;
    }
    let rest: Vec<&str> = toks.collect();
    Some(GridRow {
        code: first.to_string(),
        name: rest.join(" "),
        mechanism: String::new(),
    })
}

fn read_grid_page(s: &UiaSession) -> Result<Vec<GridRow>> {
    let grid = find_by_id(s, "SampleGrid")?;
    let rows = collect_table_rows(s, &grid)?;
    let mut out = Vec::new();
    for r in rows.iter() {
        if let Some(g) = parse_grid_row(s, r) {
            out.push(g);
        }
    }
    Ok(out)
}

fn find_grid_row_by_code(s: &UiaSession, code: &str) -> Result<Option<IUIAutomationElement>> {
    let grid = find_by_id(s, "SampleGrid")?;
    let rows = collect_table_rows(s, &grid)?;
    for r in rows {
        if let Some(g) = parse_grid_row(s, &r) {
            if g.code.eq_ignore_ascii_case(code.trim()) {
                return Ok(Some(r));
            }
        }
    }
    Ok(None)
}

/// 清單目前內容的簡易特徵（列數 + 第一筆 / 最後一筆代號），用來判斷清單是否已重新載入
fn grid_signature(s: &UiaSession) -> String {
    let Ok(grid) = find_by_id(s, "SampleGrid") else {
        return String::new();
    };
    let Ok(rows) = collect_table_rows(s, &grid) else {
        return String::new();
    };
    let first = rows
        .iter()
        .find_map(|r| parse_grid_row(s, r))
        .map(|g| g.code)
        .unwrap_or_default();
    let last = rows
        .iter()
        .rev()
        .find_map(|r| parse_grid_row(s, r))
        .map(|g| g.code)
        .unwrap_or_default();
    format!("{}|{}|{}", rows.len(), first, last)
}

/// 「讀取中...」提示是否正在顯示
fn grid_loading(s: &UiaSession) -> bool {
    match find_by_id(s, "load_SampleGrid") {
        Ok(el) => unsafe { el.CurrentBoundingRectangle() }
            .map(|rc| rc.right > rc.left && rc.bottom > rc.top)
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// 查詢 / 翻頁後等待清單重新載入並穩定。
/// 清單內容與 `before` 不同才算已更新；超過 3 秒內容仍相同，視為結果沒變。
fn wait_grid_after_query(
    s: &mut UiaSession,
    before: &str,
    timeout: Duration,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<()> {
    let started = Instant::now();
    let deadline = started + timeout;
    let mut changed = false;
    let mut last = String::new();
    let mut stable = 0u32;
    thread::sleep(Duration::from_millis(500));
    while Instant::now() < deadline {
        check_cancel()?;
        refresh_root(s);
        if grid_loading(s) {
            stable = 0;
            thread::sleep(Duration::from_millis(300));
            continue;
        }
        let sig = grid_signature(s);
        if !changed && sig != before {
            changed = true;
        }
        let may_accept = changed || started.elapsed() >= Duration::from_secs(3);
        if sig == last {
            stable += 1;
        } else {
            stable = 0;
            last = sig;
        }
        if may_accept && stable >= 2 {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(400));
    }
    emit_log(tx, "WARN", "等待清單載入逾時，以目前畫面內容為準");
    Ok(())
}

fn grid_total_pages(s: &UiaSession) -> Option<usize> {
    for id in ["sp_1_SampleGrid_toppager", "sp_1_SampleGridPager"] {
        if let Ok(el) = find_by_id(s, id) {
            let text = get_element_text(s, &el);
            let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<usize>() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
    }
    None
}

// ---------- 程式表單欄位（#jobParaTb / #programSet） ----------

struct RawField {
    html_id: String,
    label: String,
    tag: String,
    required: bool,
}

#[derive(Default)]
struct ScanFields {
    /// 尚未歸屬到欄位的標籤文字
    parts: Vec<String>,
    star: bool,
    fields: Vec<RawField>,
    nodes: usize,
    /// 上一個欄位所在的垂直位置（同一水平列的文字、選項不當成下一個欄位的標籤）
    last_y: Option<i32>,
}

/// 這些 id 是排程固定欄位，不是批次程式參數
const FIXED_FORM_IDS: &[&str] = &[
    "preWork",
    "rearWork",
    "expectExeDate",
    "expectExeTime",
    "reqOPConfirm",
    "preJobSn1",
    "preJobSn2",
    "preJobSn3",
    "reWorkSn",
    "reqEmail",
    "mailRecipients",
    "mailRecipientsTr",
    "jobCodeNumber",
    "jobName",
    "jobExecutionSn",
];

fn center_y(el: &IUIAutomationElement) -> Option<i32> {
    let rc = unsafe { el.CurrentBoundingRectangle() }.ok()?;
    if rc.bottom <= rc.top {
        return None;
    }
    Some((rc.top + rc.bottom) / 2)
}

fn push_label_part(st: &mut ScanFields, el: &IUIAutomationElement) {
    let name = unsafe { el.CurrentName() }
        .map(|b| b.to_string())
        .unwrap_or_default();
    let t = name.trim();
    if t.is_empty() {
        return;
    }
    if let (Some(py), Some(cy)) = (st.last_y, center_y(el)) {
        if (cy - py).abs() <= 8 {
            return;
        }
    }
    if t.contains('*') {
        st.star = true;
    }
    let cleaned = t.replace('*', "").replace('：', "").replace(':', "");
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if !cleaned.is_empty() {
        st.parts.push(cleaned);
    }
}

fn add_field(el: &IUIAutomationElement, tag: &str, st: &mut ScanFields) {
    let id = unsafe { el.CurrentAutomationId() }
        .map(|b| b.to_string())
        .unwrap_or_default();
    let id = id.trim().to_string();
    if id.is_empty() {
        return;
    }
    let cy = center_y(el);
    // 與上一個欄位同一水平列（同欄位的第 2 個輸入框、單選 / 複選選項）→ 只取第一個
    let same_row = match (st.last_y, cy) {
        (Some(py), Some(c)) => (c - py).abs() <= 8,
        _ => false,
    };
    if same_row || st.fields.iter().any(|f| f.html_id == id) {
        st.parts.clear();
        st.star = false;
        return;
    }
    let label = st.parts.join(" ");
    st.fields.push(RawField {
        html_id: id,
        label,
        tag: tag.to_string(),
        required: st.star,
    });
    st.parts.clear();
    st.star = false;
    st.last_y = cy;
}

fn scan_node(s: &UiaSession, el: &IUIAutomationElement, st: &mut ScanFields, depth: usize) {
    if depth > 25 || st.nodes > 4000 {
        return;
    }
    let Ok(cond) = (unsafe { s.uia.CreateTrueCondition() }) else {
        return;
    };
    let Ok(arr) = (unsafe { el.FindAll(TreeScope_Children, &cond) }) else {
        return;
    };
    let len = unsafe { arr.Length().unwrap_or(0) };
    if len == 0 {
        // 葉節點（例如 th 裡的純文字）：名稱當作標籤文字
        push_label_part(st, el);
        return;
    }
    for i in 0..len {
        let Ok(child) = (unsafe { arr.GetElement(i) }) else {
            continue;
        };
        st.nodes += 1;
        let ct = unsafe { child.CurrentControlType() }.unwrap_or(UIA_CustomControlTypeId);
        if ct == UIA_ComboBoxControlTypeId {
            add_field(&child, "select", st);
        } else if ct == UIA_EditControlTypeId
            || ct == UIA_CheckBoxControlTypeId
            || ct == UIA_RadioButtonControlTypeId
        {
            add_field(&child, "input", st);
        } else if ct == UIA_ButtonControlTypeId
            || ct == UIA_ImageControlTypeId
            || ct == UIA_HyperlinkControlTypeId
        {
            continue;
        } else {
            scan_node(s, &child, st, depth + 1);
        }
    }
}

/// 讀取目前表單上的參數欄位（工作參數 #jobParaTb → JOB、程式參數 #programSet → PROGRAM）
fn scan_form_fields_tree(s: &UiaSession) -> Vec<ProgramField> {
    let mut out: Vec<ProgramField> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut order = 0i32;
    for (cid, scope) in [("jobParaTb", "JOB"), ("programSet", "PROGRAM")] {
        let Ok(container) = find_by_id(s, cid) else {
            continue;
        };
        let mut st = ScanFields::default();
        scan_node(s, &container, &mut st, 0);
        for rf in st.fields {
            if FIXED_FORM_IDS.contains(&rf.html_id.as_str()) {
                continue;
            }
            if !seen_ids.insert(rf.html_id.clone()) {
                continue;
            }
            // 欄位名稱不能重複 / 不能空白
            let mut label = rf.label.trim().to_string();
            if label.is_empty() {
                label = rf.html_id.clone();
            }
            if seen_labels.contains(&label) {
                label = format!("{label}({})", rf.html_id);
            }
            seen_labels.insert(label.clone());
            out.push(ProgramField {
                id: None,
                program_id: 0,
                field_scope: scope.to_string(),
                html_id: rf.html_id.clone(),
                html_name: rf.html_id,
                label,
                tag_type: rf.tag,
                max_length: 0,
                is_required: rf.required,
                sort_order: order,
                year_ad: false,
            });
            order += 1;
        }
    }
    out
}


// ---------- 整頁掃描（不依賴容器 id；容器常不會出現在 UIA 樹） ----------

struct FlatItem {
    /// 1 = 下拉選單、2 = 輸入類欄位、3 = 文字
    kind: u8,
    id: String,
    name: String,
    left: i32,
    right: i32,
    cy: i32,
    valid: bool,
}

fn flatten_page(s: &UiaSession) -> Vec<FlatItem> {
    let mut out = Vec::new();
    let Ok(all) = (unsafe { s.uia.CreateTrueCondition() }) else {
        return out;
    };
    let Ok(arr) = (unsafe { s.root.FindAll(TreeScope_Descendants, &all) }) else {
        return out;
    };
    let len = unsafe { arr.Length().unwrap_or(0) }.min(15000);
    for i in 0..len {
        let Ok(el) = (unsafe { arr.GetElement(i) }) else {
            continue;
        };
        let ct = unsafe { el.CurrentControlType() }.unwrap_or(UIA_CustomControlTypeId);
        let kind: u8 = if ct == UIA_ComboBoxControlTypeId {
            1
        } else if ct == UIA_EditControlTypeId
            || ct == UIA_CheckBoxControlTypeId
            || ct == UIA_RadioButtonControlTypeId
        {
            2
        } else if ct == UIA_TextControlTypeId {
            3
        } else {
            continue;
        };
        let id = unsafe { el.CurrentAutomationId() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let name = unsafe { el.CurrentName() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        if kind == 3 && name.trim().is_empty() {
            continue;
        }
        if kind != 3 && id.trim().is_empty() {
            continue;
        }
        let (left, right, cy, valid) = match unsafe { el.CurrentBoundingRectangle() } {
            Ok(r) if r.bottom > r.top && r.right > r.left => {
                (r.left, r.right, (r.top + r.bottom) / 2, true)
            }
            _ => (0, 0, 0, false),
        };
        out.push(FlatItem {
            kind,
            id: id.trim().to_string(),
            name,
            left,
            right,
            cy,
            valid,
        });
    }
    out
}

fn clean_label_text(t: &str) -> String {
    let c = t.replace('*', "").replace('：', "").replace(':', "");
    c.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 以整頁的輸入欄位與文字位置，找出「工作參數 / 程式參數」兩個區塊內的欄位
fn scan_form_fields_flat(s: &UiaSession) -> (Vec<ProgramField>, String) {
    let items = flatten_page(s);
    let header_cy = |key: &str| -> Option<i32> {
        items
            .iter()
            .find(|it| it.kind == 3 && it.valid && it.name.contains(key))
            .map(|it| it.cy)
    };
    let job_hdr = header_cy("工作參數設定");
    let prog_hdr = header_cy("程式參數設定");
    let note_hdr = header_cy("前後置工作備註");
    let by_region = matches!((job_hdr, note_hdr), (Some(a), Some(b)) if b > a);

    let mut picked: Vec<(usize, &FlatItem, &'static str)> = Vec::new();
    for (idx, it) in items.iter().enumerate().filter(|(_, it)| it.kind != 3) {
        if FIXED_FORM_IDS.contains(&it.id.as_str()) {
            continue;
        }
        let by_prefix = it.id.starts_with("programParameter");
        let scope: &'static str = if by_region && it.valid {
            let (a, b) = (job_hdr.unwrap_or(0), note_hdr.unwrap_or(0));
            if it.cy <= a || it.cy >= b {
                if by_prefix { "PROGRAM" } else { continue }
            } else if by_prefix || prog_hdr.map(|p| it.cy > p).unwrap_or(false) {
                "PROGRAM"
            } else {
                "JOB"
            }
        } else if by_prefix {
            "PROGRAM"
        } else if it.id.starts_with("jobParameter") || it.id.starts_with("jobPara") {
            "JOB"
        } else {
            continue;
        };
        picked.push((idx, it, scope));
    }

    let mut out: Vec<ProgramField> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut prev_cy: Option<i32> = None;
    let mut prev_idx: usize = 0;
    let mut order = 0i32;
    for (idx, it, scope) in picked {
        if !seen_ids.insert(it.id.clone()) {
            continue;
        }
        // 與上一個欄位同一水平列（同欄位的第 2 個輸入框、單選 / 複選選項）→ 只取第一個
        if let (Some(p), true) = (prev_cy, it.valid) {
            if (it.cy - p).abs() <= 8 {
                continue;
            }
        }
        // 標籤：同一水平列、位於欄位左側的文字
        let mut texts: Vec<&FlatItem> = items
            .iter()
            .filter(|t| {
                t.kind == 3
                    && t.valid
                    && it.valid
                    && (t.cy - it.cy).abs() <= 10
                    && t.right <= it.left + 4
            })
            .collect();
        texts.sort_by_key(|t| t.left);
        let mut required = texts.iter().any(|t| t.name.contains('*'));
        let mut label = texts
            .iter()
            .map(|t| clean_label_text(&t.name))
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if label.is_empty() {
            // 後備：欄位位置讀不到（例如捲出畫面）時，往前找最近的標籤文字（th 的文字與 * 號）
            let lo = prev_idx.max(idx.saturating_sub(8));
            for t in items[lo..idx].iter().rev() {
                if t.kind != 3 {
                    break;
                }
                let c = clean_label_text(&t.name);
                if t.name.contains('*') {
                    required = true;
                }
                if !c.is_empty() {
                    label = c;
                    break;
                }
            }
        }
        if label.is_empty() {
            label = it.id.clone();
        }
        if seen_labels.contains(&label) {
            label = format!("{label}({})", it.id);
        }
        seen_labels.insert(label.clone());
        out.push(ProgramField {
            id: None,
            program_id: 0,
            field_scope: scope.to_string(),
            html_id: it.id.clone(),
            html_name: it.id.clone(),
            label,
            tag_type: if it.kind == 1 { "select" } else { "input" }.to_string(),
            max_length: 0,
            is_required: required,
            sort_order: order,
            year_ad: false,
        });
        order += 1;
        prev_cy = if it.valid { Some(it.cy) } else { None };
        prev_idx = idx;
    }
    let diag = format!(
        "整頁掃描：輸入/文字節點 {} 個，區塊定位={}（工作參數標題={}，程式參數標題={}，備註標題={}）",
        items.len(),
        if by_region { "位置" } else { "id 字首" },
        job_hdr.is_some(),
        prog_hdr.is_some(),
        note_hdr.is_some()
    );
    (out, diag)
}

/// 讀取目前表單上的參數欄位：先用整頁掃描，讀不到再退回容器掃描
fn scan_form_fields(s: &UiaSession) -> Vec<ProgramField> {
    let (flat, _) = scan_form_fields_flat(s);
    if !flat.is_empty() {
        return flat;
    }
    scan_form_fields_tree(s)
}

/// 參數欄位多半在表單開啟後才由網頁動態長出：連續讀到相同結果才視為穩定
fn read_form_fields_stable(
    s: &mut UiaSession,
    timeout: Duration,
    tx: &UnboundedSender<RunnerEvent>,
) -> Result<Vec<ProgramField>> {
    let started = Instant::now();
    let max_wait = timeout.min(Duration::from_secs(20));
    thread::sleep(Duration::from_millis(1200));
    let mut last: Vec<String> = Vec::new();
    let mut stable = 0u32;
    loop {
        check_cancel()?;
        refresh_root(s);
        let cur = scan_form_fields(s);
        let sig: Vec<String> = cur.iter().map(|f| f.html_id.clone()).collect();
        if sig == last {
            stable += 1;
        } else {
            stable = 0;
            last = sig;
        }
        if stable >= 2 || started.elapsed() >= max_wait {
            if stable < 2 {
                emit_log(tx, "WARN", "欄位讀取結果尚未穩定，以目前讀到的內容為準");
            }
            return Ok(cur);
        }
        thread::sleep(Duration::from_millis(500));
    }
}
