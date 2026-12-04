//! OAuth sign-in for the web build in this shell. Providers send a desktop app back to a loopback
//! address, and only redeem codes cross-origin for browser apps, so both ends run here.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value as Json;
use tauri::{AppHandle, Url};
use tauri_plugin_oauth::{OauthConfig, cancel, start_with_config};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;
use tokio::time::timeout;

/// Long enough to sign in with a second factor, short enough not to hold a port open for good.
const SIGN_IN_TIME: Duration = Duration::from_mins(10);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Redirect {
    redirect_uri: String,
    callback: String,
}

/// Opens `url` in the browser with a loopback `redirect_uri` added, and answers with the address
/// the provider sent the browser back to. `done` is the page the browser then shows.
#[tauri::command]
pub(crate) async fn oauth_authorize(
    app: AppHandle,
    url: String,
    done: String,
) -> Result<Redirect, String> {
    let (sender, receiver) = oneshot::channel();
    let sender = Mutex::new(Some(sender));
    let config = OauthConfig {
        ports: None,
        response: Some(format!("<html><body><p>{}</p></body></html>", escape(&done)).into()),
        redirect_uri: None,
    };
    let port = start_with_config(config, move |callback| {
        if let Some(sender) = sender.lock().ok().and_then(|mut slot| slot.take()) {
            let _ = sender.send(callback);
        }
    })
    .map_err(|error| error.to_string())?;

    let redirect_uri = format!("http://127.0.0.1:{port}");
    let mut url = Url::parse(&url).map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("redirect_uri", &redirect_uri);
    if let Err(error) = app.opener().open_url(url.as_str(), None::<&str>) {
        let _ = cancel(port);
        return Err(error.to_string());
    }

    if let Ok(Ok(callback)) = timeout(SIGN_IN_TIME, receiver).await {
        return Ok(Redirect {
            redirect_uri,
            callback,
        });
    }
    let _ = cancel(port);
    Err("the sign-in was not finished".to_owned())
}

/// Posts a token request and answers with the provider's JSON, an error response included.
#[tauri::command]
pub(crate) async fn oauth_token(
    url: String,
    form: HashMap<String, String>,
) -> Result<Json, String> {
    let url = Url::parse(&url).map_err(|error| error.to_string())?;
    if url.scheme() != "https" {
        return Err("token endpoints are https".to_owned());
    }
    reqwest::Client::new()
        .post(url)
        .form(&form)
        .send()
        .await
        .map_err(|error| error.to_string())?
        .json()
        .await
        .map_err(|error| error.to_string())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::escape;

    #[test]
    fn the_done_page_shows_its_text_as_text() {
        assert_eq!(escape("<b>a & b</b>"), "&lt;b&gt;a &amp; b&lt;/b&gt;");
    }
}
