// 詰将棋AI デスクトップ版。
// 画面とエンジンはブラウザ版（web/、WebAssembly）をそのまま使い、Windows 標準の WebView2 のウィンドウで開く。
// リリース版ではコンソールの黒い窓を出さない。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use base64::Engine as _;
use tauri_plugin_dialog::DialogExt;

/// 画面から渡された中身（base64）を、利用者が選んだ場所に保存する。
/// ウィンドウ（WebView2）の中ではブラウザのダウンロードが働かないため、画面の保存はすべてここを通す。
/// 戻り値は保存した場所。保存先の選択を取り消したときは None。
#[tauri::command]
async fn save_file(app: tauri::AppHandle, name: String, data: String) -> Result<Option<String>, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|e| format!("保存する中身を読めません：{e}"))?;
    let mut dialog = app.dialog().file().set_file_name(&name);
    // 拡張子に合わせて、ファイルの種類の欄を出す
    if let Some(ext) = std::path::Path::new(&name).extension().and_then(|e| e.to_str()) {
        let label = match ext.to_ascii_lowercase().as_str() {
            "json" => "問題ファイル（JSON）",
            "kif" => "KIF 棋譜",
            "png" => "PNG 画像",
            _ => "ファイル",
        };
        dialog = dialog.add_filter(label, &[ext]);
    }
    // 保存先を選ぶ画面を出して、選ばれるまで待つ（非同期のコマンドなので画面の処理は止めない）
    let Some(path) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| format!("保存先を扱えません：{e}"))?;
    std::fs::write(&path, bytes).map_err(|e| format!("{}：{e}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

fn main() {
    tauri::Builder::default()
        // 作者のホームページなどのリンクを、いつものブラウザで開くため
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![save_file])
        .run(tauri::generate_context!())
        .expect("TsumeShogimaster の起動に失敗しました");
}
