# YCM 共用批次排程自動化執行系統 — 設計說明

> 專案名稱：`ycm_batch_scheduler`（GPUI 通用版）｜語言：Rust（edition 2021）｜UI：GPUI + gpui-component｜資料庫：SQLite（rusqlite bundled）｜自動化：Windows UI Automation（操控 Edge）

---

## 1. 系統目的

YCM（財政部財政資訊中心批次作業系統）的批次程式需要人工逐支開啟、填寫參數、送出（F8）。本系統把這個流程自動化：

1. 把 YCM 批次程式的**工作代號與欄位**建檔（可由網頁自動匯入）。
2. 為每個欄位設定**預設輸入值規則**（如「執行日前一個月」、「本年最後 1 日」），執行時依「執行日」自動換算。
3. 將多支程式組成**執行清單 / 群組**，依排程規則（每月、每周、最後一天、指定日期）展開成多個執行日。
4. 預覽每個日期的轉換結果，確認後**自動操控 Edge** 開啟 YCM、填寫參數並送出，並記錄日誌。
5. 為批次程式維護**執行結果通知 EMAIL**（依批次程式 + 年月），執行時自動填入網頁。

---

## 2. 整體架構

```
┌──────────────────────────── main.rs ────────────────────────────┐
│ 開啟 ycm_scheduler.db → init_db → 建 tokio runtime → 啟動 GPUI  │
└───────────────┬─────────────────────────────────────────────────┘
                │ Arc<Mutex<Connection>> + Arc<tokio Runtime>
        ┌───────▼────────┐        ┌───────────────────────────┐
        │ app/ (UI 層)    │──────▶│ db/ (schema + Repository)  │
        │ BatchScheduler │        └───────────────────────────┘
        │ App（單一視圖） │        ┌───────────────────────────┐
        │                │──────▶│ engine/ (規則解析、排程展開、│
        └───────┬────────┘        │  執行引擎、UIA 自動化)      │
                │                 └───────────────────────────┘
                │ mpsc<RunnerEvent>（日誌 / 進度 / 完成 / 失敗）
                ▼
          執行主控台畫面
```

專案同時是 **library**（`src/lib.rs`：`db`、`engine`、`models`、`parser`、`ui`）與 **binary**（`src/main.rs` + `src/app/`、`src/theme.rs`）。引擎與資料層不依賴 UI 的畫面狀態，可單獨測試。

### 2.1 目錄結構

| 路徑 | 說明 |
|---|---|
| `src/main.rs` | 程式進入點：資料庫、tokio、視窗（啟動即最大化，標題「YCM 共用批次排程自動化執行系統」） |
| `src/theme.rs` | 配色（綠色系）與 gpui-component 主題套用 |
| `src/models.rs` | 資料模型（Program、ProgramField、DefaultValue、JobGroup、GroupItem、EmailSetting、ScheduleRule…） |
| `src/db/schema.rs` | 建表與資料庫遷移（`init_db`） |
| `src/db/repository.rs` | `Repository`：全部資料存取與 EMAIL 輔助函式 |
| `src/engine/param_resolver.rs` | 參數規則解析器（執行日 → 欄位值）、民國日期工具 `RocDateUtils` |
| `src/engine/year_format.rs` | 年度格式（民國年 / 西元年） |
| `src/engine/schedule_gen.rs` | 排程日期展開 `ScheduleGenerator` |
| `src/engine/browser_runner.rs` | 執行請求、事件、日誌、中斷旗標、`execute_group` 入口 |
| `src/engine/uia_runner.rs` | Windows UIA 自動化（僅 `cfg(windows)`），含登入、填欄位、F6/F8、截圖 |
| `src/engine/uia_runner/win_uia/web.rs` | 網頁匯入（查詢程式清單、讀取欄位）的 UIA 實作 |
| `src/engine/web_import.rs` | 網頁匯入的資料型別與對外介面 |
| `src/parser/html_parser.rs` | 解析儲存下來的 YCM HTML 表單，取得程式與欄位 |
| `src/app/*.rs` | UI 層：各畫面的狀態、動作與渲染（見第 5 節） |
| `src/ui/*.rs` | 舊版輕量視圖狀態（如 `RunnerViewState`） |
| `build.rs` | Windows 資源（winresource） |

---

## 3. 資料模型（SQLite）

資料庫檔 `ycm_scheduler.db`（啟動時於工作目錄開啟）。`init_db` 以 `CREATE TABLE IF NOT EXISTS` 建表，並以 `PRAGMA table_info` 檢查後 `ALTER TABLE` 補欄位，舊資料庫可原地升級。

| 資料表 | 用途 | 重點欄位 |
|---|---|---|
| `sys_config` | 系統設定（key/value） | `edge_path`、`target_url`、`default_pin`、`screenshot_dir`、`action_timeout_sec`，以及遷移旗標 |
| `custom_variables` | 自訂變數 | `var_key`、`var_value`、`description`（樣板 `{變數}` 與 `{MONTH_MAIL}` 使用） |
| `programs` | 批次程式 | `job_code`（唯一）、`job_name` |
| `program_fields` | 程式欄位 | `html_id`、`label`、`tag_type`、`is_required`、`sort_order`、`year_ad`（0 民國 / 1 西元） |
| `default_values` | 預設輸入值選項（下拉選單） | `name`（唯一）、`rule_code`、`rule_value`、`sort_order` |
| `field_defaults` | 欄位 ↔ 預設輸入值 | `field_id`（PK）、`default_id` |
| `job_groups` | 群組 | `group_name`、`description`、`group_mode`、`schedule_rule_json` |
| `group_items` | 群組內步驟 | `step_order`、`expect_exe_time`、`link_prev_sn`、`req_email`、`mail_recipients`… |
| `group_item_params` | 群組步驟舊有參數規則 | `rule_code`、`rule_value` |
| **`email_settings`** | **EMAIL 設定** | `program_id`、`ym`（5 碼民國年月 YYYMM）、`emails`；`UNIQUE(program_id, ym)`，刪除程式時連帶刪除 |

### 遷移與初始化重點
- **年度格式遷移**（`migrate_year_format`）：舊版把西元年存成規則值後綴 `:AD`，只執行一次，改成每欄位的 `year_ad`，並移除後綴。
- **預設輸入值**：只在第一次建庫時寫入內建清單（`default_values_seeded` 旗標），之後以資料表為準，使用者可新增 / 修改 / 刪除 / 拖曳排序。
- 啟用 `PRAGMA foreign_keys = ON`，刪除程式 / 群組會連帶清除子資料。

---

## 4. 核心機制

### 4.1 參數規則解析（`ParamResolver`）
以「執行日（base_date）」為基準，把規則轉成實際字串。

| 規則碼 | 說明 |
|---|---|
| `E1`~`E8` | 執行日往前 0~7 天（年月日） |
| `E9`、`EA`~`EC` | 當月 / 前 1~3 月的月份（MM） |
| `ED`~`EG` | 當月 / 前 1~3 月的年月 |
| `DAY_OFFSET` / `MONTH_OFFSET` | 日 / 月偏移，如 `+8`、`-1` |
| `MONTH_EDGE` | 月初月底：`MONTH_FIRST/LAST`、`PREV_MONTH_FIRST/LAST` |
| `DATE_EDGE` | 前 1 季 / 前半年 / 本年 的第一日 / 最後一日，可加 `:-4` 平移年度 |
| `LAST_YEAR_MONTH`、`PREV_YEAR` | 去年某月、以前年度 |
| `WEEK_DAY` | 本週星期 |
| `STATIC` / `CUSTOM_TEMPLATE` | 固定文字 / 樣板（`{E1}`、自訂變數、`{MONTH_MAIL}` → `MONTH_MAIL_<MM>`） |

輸出的年度格式由欄位的 `year_ad` 決定（`YearFormat`）：民國年（預設，`1151127`）或西元年（`20261127`）。月份類規則（只輸出 MM）與年度格式無關。

### 4.2 排程日期展開（`ScheduleGenerator`）
`ScheduleRule { years, range_mode, schedule_mode, default_time }`：

- 範圍：`AllYear`（整年度）或 `CustomRange`（起訖日）
- 模式：`Monthly`（指定日 / 最後一天）、`Weekly`（星期勾選）、`SpecificDates`（指定日期，不受年度限制）、`SingleRun`
- 輸出 `GeneratedScheduleItem { roc_date, roc_date_raw, exe_time }`

### 4.3 執行引擎
- 入口：`browser_runner::execute_group(req, tx)`；實際自動化在 `uia_runner::execute_uia`（Windows 專用，於獨立 UIA/COM 執行緒運行）。
- `ExecutionRequest`：`config`（Edge 路徑、網址、PIN、截圖目錄、逾時、是否預演）、`steps`（程式 + 參數）、`schedule_dates`、`custom_vars`、`param_overrides`（預覽頁手動修改值）、`mail_overrides`（EMAIL 設定讀到的收件者）。
- 流程：開啟 Edge 導向網址 → 登入檢查（已登入錨點 `#headerUserInfo` 或輸入 PIN）→ 等待 `#SampleGrid` → **對每個日期 × 每支程式**：開啟程式、等欄位長出、填寫參數、設定固定欄位（`reqOPConfirm`、`reqEmail`、收件者、前置序號、`expectExeDate`…）→ 正式執行時點 `#btnF8` 送出，之後以 `#btnF6`（修改再執行）串接下一步。
- **預演模式**：照流程填寫，但不點 F8。
- 事件回報 `RunnerEvent`：`Log`、`StatusChanged`、`JobSnCaptured`、`ScreenshotSaved`、`StepProgress`、`Completed`、`Failed`、`Cancelled`，由 UI 以 mpsc 接收顯示。
- **中斷**：全域旗標 `CANCEL_REQUESTED`，引擎在步驟與等待迴圈檢查。
- **日誌**：同時寫入 `logs/ycm_run_YYYYMMDD.log`。
- 填值策略（`set_element_value`）：先讀回比對（忽略格式字元），已相符不重填 → ValuePattern 設值並讀回驗證 → 失敗才改用滑鼠點選 + 鍵盤輸入。

### 4.4 EMAIL 設定（本次新增）
- **key**：批次程式 + 5 碼民國年月（YYYMM）。
- **維護**：執行清單標題列「EMAIL設定」鍵（在「移除所有清單」左邊）→ modal。欄位：批次程式（下拉，帶已建檔工作代號）、日期（5 碼數字，月份 01~12）、EMAIL（可用 `;` `,` 空白 換行分隔，儲存時正規化為以 `;` 分隔、去重、檢查格式）。modal 內可修改 / 刪除既有設定；同 key 重複儲存即覆蓋。
- **讀取**：按「下一步」進入排程預覽後，每個日期頁籤中，有勾「發送mail通知」的程式以「工作代號（program_id）+ 該日期 YYYMM」讀取，顯示於該程式卡片；讀不到以橘色提示。（執行清單可能跨月，故逐日期查詢。）
- **執行**：按「開始執行」時，對每個「日期 × 程式」組出 `mail_overrides`；引擎將 EMAIL 填入網頁 `#mailRecipientsTr`：
  1. 節點本身支援 ValuePattern → 直接填；
  2. 否則（表格列）→ 填入列內第一個 Edit / Document 控制項；
  3. 找不到 → 退回原本的 `#mailRecipients`。
  沒有 EMAIL 設定時，沿用 `group_items.mail_recipients` 的舊行為。
- 相關輔助：`normalize_emails()`、`roc_ym_of()`、`Repository::{list/upsert/delete/get}_email_setting`、`email_map()`。

---

## 5. UI 層（`src/app/`）

單一主視圖 `BatchSchedulerApp`（`app/mod.rs`），以 `NavTab` 切換畫面；狀態集中在結構欄位，畫面渲染拆在各檔案的 `impl BatchSchedulerApp`。

| 畫面（NavTab） | 檔案 | 功能 |
|---|---|---|
| 批次程式新增（ProgramManager） | `program.rs` | 工作代號清單、欄位明細表、每欄位設定預設輸入值 / 自行輸入 / 年度格式；匯入 HTML |
| 網頁匯入（WebImport） | `web_import.rs` | 輸入系統別查詢 YCM 程式 → 勾選 → 自動開啟讀取欄位匯入（新增 / 不變 / 異動比對） |
| 排程設定及執行（ScheduleExec） | `schedule_exec_view.rs` | 群組清單、批次程式清單、**執行清單**（拖曳排序、預計執行時間、前置工作序號、發送mail通知、EMAIL設定）、年度與排程日期條件 |
| 群組設定（GroupSetup） | `group_setup_view.rs`、`group.rs` | 新增 / 修改群組，群組內程式的時間、順序、勾選項 |
| 排程預覽（ExecPreview） | `exec_preview_view.rs` | 總覽 + 每日期頁籤；顯示轉換後參數（可手動修改、可還原）與 EMAIL；全部日期檢視後才能「開始執行」；內含執行主控台 |
| 執行主控台 | `exec_preview_view.rs` / `runner.rs` | 進度、日誌（可依日期頁籤檢視）、中斷確認；執行中鎖住頁籤 |
| 系統設定（Settings） | `settings.rs` | Edge 路徑、正式 / 測試機、PIN、截圖目錄、逾時、自訂變數 |
| 其他 | `schedule.rs`、`group_view.rs` | 排程規則產生器、群組編輯器（舊版畫面，仍保留） |

### 共用元件與彈窗
- `helpers.rs`：`digit_input`（只允許數字並自動帶 `:` `/`）、拖曳排序（`DragRow`/`DragList`）、`dropdown_item`、`radio_item`、`labeled_input`…
- `date_picker.rs`：日期欄位的日曆選擇（民國年顯示）。
- 彈窗（絕對定位遮罩 `occlude`）：參數設定（`param_setting.rs`）、參數設定說明、離開確認、中斷確認、**EMAIL設定（`email_setting.rs`）**。下拉選單使用 `anchored + deferred` 貼齊視窗邊界，並以「closed_by 位置」避免點擊觸發即關又開。
- 清單捲動：清單本身可捲時攔截滾輪，不連動捲整個畫面。

### 典型操作流程
```
批次程式新增（建檔欄位＋預設輸入值）
   └→（可選）群組設定
        └→ 排程設定及執行：加入執行清單、設定時間/勾選、（EMAIL設定）、選年度與日期
             └→ 下一步：排程預覽（逐日檢視、可改參數、看 EMAIL）
                  └→ 開始執行（可勾預演）→ 執行主控台（日誌/進度/中斷）
```

---

## 6. 執行緒與資料流

- UI 在 GPUI 主執行緒；資料庫連線 `Arc<Mutex<Connection>>`，各處短暫 `lock()` 讀寫。
- 執行時由 tokio 啟動 `execute_group`，UIA 自動化跑在獨立執行緒（COM STA）。引擎經 `UnboundedSender<RunnerEvent>` 回報，UI 端接收後更新 `RunnerViewState` 並 `cx.notify()`。
- 預覽頁手動修改的參數以 `(roc_date_raw, program_id, field_id)` 為 key 暫存，執行時傳入引擎覆蓋規則值。

---

## 7. 平台與相依

- 自動化功能僅 **Windows**（`windows` crate：UI Automation、GDI 截圖、SendInput；需安裝 Microsoft Edge）。
- 主要相依：`gpui 0.2.2`、`gpui-component 0.5.1`、`rusqlite 0.31`、`chrono`、`serde(_json)`、`regex`、`scraper`、`tokio`、`anyhow`/`thiserror`。
- 建置：`cargo build --release`；執行檔旁會產生 `ycm_scheduler.db`、`logs/`、截圖目錄。

---

## 8. 擴充指引

| 需求 | 修改位置 |
|---|---|
| 新增規則類型 | `param_resolver.rs`（解析）＋ `param_setting.rs` 的 `PD_RULES`（設定畫面與說明） |
| 新增資料表 / 欄位 | `schema.rs`（`CREATE TABLE IF NOT EXISTS` 或 `column_exists` + `ALTER`）＋ `models.rs` ＋ `repository.rs` |
| 新增網頁固定欄位 | `uia_runner.rs` 的 `fill_step_fields_uia`；並加入 `web.rs` 的 `FIXED_FORM_IDS` 以免被當成程式參數 |
| 新增畫面 | `NavTab` 加項目 → `render.rs` 分派 → 新建 `app/xxx_view.rs` |
| 新增彈窗 | 參考 `email_setting.rs`：狀態欄位（`mod.rs`/`state.rs`）→ `render_xxx` → 在 `render.rs` 的 `.children(...)` 掛上 |

## 9. 已知限制與注意事項

- `#mailRecipientsTr` 的實際 DOM 型態以網頁為準；若與預期不同，調整 `uia_runner.rs` 的 `fill_mail_recipients`。
- 年度別選項目前為 115 / 116（`schedule_exec_view.rs`），跨年度需擴充。
- 目標網址分正式機 / 測試機，於「設定」頁切換；預演模式不送出 F8，適合驗證參數。
- 執行中使用者請勿操作 Edge 視窗（UIA 需取得焦點並可能使用鍵盤 / 滑鼠輸入）。
