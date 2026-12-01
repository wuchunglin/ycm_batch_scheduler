//! 網頁匯入：從 YCM 網頁查詢批次程式清單、讀取程式表單的參數欄位（Windows UI Automation）

use tokio::sync::mpsc::UnboundedSender;

use crate::engine::browser_runner::RunnerEvent;
use crate::models::ProgramField;

/// 網頁匯入使用的瀏覽器設定（來自「設定」頁）
#[derive(Debug, Clone)]
pub struct WebImportConfig {
    pub edge_path: String,
    pub target_url: String,
    pub pin: String,
    pub action_timeout_sec: u64,
}

/// 查詢結果清單中的一支批次程式
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebProgramEntry {
    pub job_code: String,
    pub job_name: String,
    /// 批次架構（YCM 清單的第三欄）
    pub mechanism: String,
}

/// 從程式表單讀回的資料
#[derive(Debug, Clone)]
pub struct WebProgramData {
    pub job_code: String,
    pub job_name: String,
    pub fields: Vec<ProgramField>,
}

#[derive(Debug, Clone, Default)]
pub struct WebFetchOutcome {
    pub programs: Vec<WebProgramData>,
    /// (工作代號, 失敗原因)
    pub failures: Vec<(String, String)>,
    pub cancelled: bool,
}

/// 依系統別（與選填的工作代號模糊查詢）查詢程式清單，自動翻頁讀完所有頁。
/// 查詢不到資料時回傳空清單。
pub async fn query_programs(
    cfg: WebImportConfig,
    system: String,
    fuzzy: String,
    tx: UnboundedSender<RunnerEvent>,
) -> anyhow::Result<Vec<WebProgramEntry>> {
    crate::engine::uia_runner::web_query_uia(cfg, system, fuzzy, tx).await
}

/// 逐支開啟程式表單，讀取工作代號、工作名稱與參數欄位
pub async fn fetch_programs(
    cfg: WebImportConfig,
    entries: Vec<WebProgramEntry>,
    tx: UnboundedSender<RunnerEvent>,
) -> anyhow::Result<WebFetchOutcome> {
    crate::engine::uia_runner::web_fetch_uia(cfg, entries, tx).await
}
