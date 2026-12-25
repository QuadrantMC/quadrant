use quadrant_core::rss::Article;

#[tauri::command]
pub async fn get_news() -> Result<Vec<Article>, tauri::Error> {
    quadrant_core::rss::get_news()
        .await
        .map_err(crate::command_error)
}
